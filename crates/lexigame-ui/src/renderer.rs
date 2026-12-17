use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::{
    epaint::{Primitive, WHITE_UV},
    ClippedPrimitive, Context, Event, FullOutput, ImageData, Mesh, Pos2, RawInput, Rect,
    TextureFilter, TextureId, TextureOptions, TextureWrapMode, Vec2, ViewportId, ViewportInfo,
};
use lexigame_types::NormalizedRect;
use tiny_skia::{BlendMode, Color, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::fonts::{FontDiscoveryReport, FontLoader};

/// Managed software texture backing an `egui::TextureId` (premultiplied RGBA8).
#[derive(Debug, Clone)]
struct ManagedTexture {
    width: usize,
    height: usize,
    /// Premultiplied sRGBA8 `[r, g, b, a]` bytes, row-major top-to-bottom.
    rgba_premul: Vec<u8>,
    options: TextureOptions,
}

impl ManagedTexture {
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        if self.width == 0 || self.height == 0 || self.rgba_premul.is_empty() {
            return [1.0, 1.0, 1.0, 1.0];
        }

        let u = wrap_uv(u, self.options.wrap_mode);
        let v = wrap_uv(v, self.options.wrap_mode);

        match self.options.magnification {
            TextureFilter::Nearest => {
                let ix = ((u * (self.width as f32)).floor() as isize)
                    .clamp(0, self.width as isize - 1) as usize;
                let iy = ((v * (self.height as f32)).floor() as isize)
                    .clamp(0, self.height as isize - 1) as usize;
                self.texel_f32(ix, iy)
            }
            TextureFilter::Linear => {
                let fx = u * (self.width as f32) - 0.5;
                let fy = v * (self.height as f32) - 0.5;
                let x0 = fx.floor() as isize;
                let y0 = fy.floor() as isize;
                let tx = fx - (x0 as f32);
                let ty = fy - (y0 as f32);

                let ix0 = x0.clamp(0, self.width as isize - 1) as usize;
                let ix1 = (x0 + 1).clamp(0, self.width as isize - 1) as usize;
                let iy0 = y0.clamp(0, self.height as isize - 1) as usize;
                let iy1 = (y0 + 1).clamp(0, self.height as isize - 1) as usize;

                let c00 = self.texel_f32(ix0, iy0);
                let c10 = self.texel_f32(ix1, iy0);
                let c01 = self.texel_f32(ix0, iy1);
                let c11 = self.texel_f32(ix1, iy1);

                let mut out = [0.0_f32; 4];
                for i in 0..4 {
                    let top = c00[i] + (c10[i] - c00[i]) * tx;
                    let bot = c01[i] + (c11[i] - c01[i]) * tx;
                    out[i] = top + (bot - top) * ty;
                }
                out
            }
        }
    }

    #[inline]
    fn texel_f32(&self, x: usize, y: usize) -> [f32; 4] {
        let idx = (y * self.width + x) * 4;
        [
            self.rgba_premul[idx] as f32 / 255.0,
            self.rgba_premul[idx + 1] as f32 / 255.0,
            self.rgba_premul[idx + 2] as f32 / 255.0,
            self.rgba_premul[idx + 3] as f32 / 255.0,
        ]
    }
}

#[inline]
fn wrap_uv(val: f32, mode: TextureWrapMode) -> f32 {
    match mode {
        TextureWrapMode::ClampToEdge => val.clamp(0.0, 1.0),
        TextureWrapMode::Repeat => val.rem_euclid(1.0),
        TextureWrapMode::MirroredRepeat => {
            let t = val.rem_euclid(2.0);
            if t <= 1.0 {
                t
            } else {
                2.0 - t
            }
        }
    }
}

/// Borrowed view of the latest software-rasterized frame.
#[derive(Debug)]
pub struct RenderedFrameRef<'a> {
    pub width_px: u32,
    pub height_px: u32,
    pub pixels_per_point: f32,
    /// Premultiplied RGBA8 bytes (direct backing buffer of `tiny_skia::Pixmap`).
    pub rgba_bytes: &'a [u8],
    /// Premultiplied BGRA8 / little-endian ARGB8888 bytes (`[b, g, r, a]`, `softbuffer` / Wayland `wl_shm` compatible).
    pub bgra_bytes: &'a [u8],
    pub frame_number: u64,
    pub repaint_delay: Duration,
}

impl RenderedFrameRef<'_> {
    /// Writes `ARGB8888` (`0xAARRGGBB`) or `0x00RRGGBB` words into a `softbuffer` `[u32]` slice.
    pub fn write_softbuffer_u32(&self, dst: &mut [u32], preserve_alpha: bool) {
        let count = (self.width_px as usize * self.height_px as usize).min(dst.len());
        for (idx, pixel) in self.bgra_bytes.chunks_exact(4).take(count).enumerate() {
            let b = pixel[0] as u32;
            let g = pixel[1] as u32;
            let r = pixel[2] as u32;
            let a = if preserve_alpha { pixel[3] as u32 } else { 0 };
            dst[idx] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
}

/// Pure-Rust offscreen `egui 0.38` + `tiny-skia 0.12` + `fontdb 0.24` software rasterizer.
pub struct UiRenderer {
    ctx: Context,
    font_report: FontDiscoveryReport,
    textures: HashMap<TextureId, ManagedTexture>,
    pixmap: Pixmap,
    bgra_buffer: Vec<u8>,
    pending_events: Vec<Event>,
    dirty: bool,
    last_logical_size: [u32; 2],
    last_pixels_per_point: f32,
    last_render_at: Instant,
    start_time: Instant,
    next_repaint_delay: Duration,
    frame_number: u64,
}

impl UiRenderer {
    /// Initializes `UiRenderer` with system font discovery via `fontdb` + `ab_glyph`
    /// and configures LexiGame's crisp dark-slate styling.
    pub fn new(logical_width: u32, logical_height: u32, pixels_per_point: f32) -> Self {
        let (font_defs, font_report) = FontLoader::discover_and_build_definitions();
        Self::with_fonts(
            logical_width,
            logical_height,
            pixels_per_point,
            font_defs,
            font_report,
        )
    }

    /// Initializes `UiRenderer` with explicit `FontDefinitions` (useful for testing fallback behavior).
    pub fn with_fonts(
        logical_width: u32,
        logical_height: u32,
        pixels_per_point: f32,
        font_defs: egui::FontDefinitions,
        font_report: FontDiscoveryReport,
    ) -> Self {
        let ctx = Context::default();
        ctx.set_fonts(font_defs);

        let scale = pixels_per_point.max(0.5);
        let phys_w = ((logical_width.max(1) as f32) * scale).round().max(1.0) as u32;
        let phys_h = ((logical_height.max(1) as f32) * scale).round().max(1.0) as u32;
        let pixmap = Pixmap::new(phys_w, phys_h).expect("valid pixmap dimensions");
        let bgra_buffer = vec![0u8; (phys_w as usize) * (phys_h as usize) * 4];
        let now = Instant::now();

        Self {
            ctx,
            font_report,
            textures: HashMap::new(),
            pixmap,
            bgra_buffer,
            pending_events: Vec::new(),
            dirty: true,
            last_logical_size: [logical_width, logical_height],
            last_pixels_per_point: scale,
            last_render_at: now,
            start_time: now,
            next_repaint_delay: Duration::ZERO,
            frame_number: 0,
        }
    }

    pub fn egui_context(&self) -> &Context {
        &self.ctx
    }

    pub fn font_report(&self) -> &FontDiscoveryReport {
        &self.font_report
    }

    pub fn frame_number(&self) -> u64 {
        self.frame_number
    }

    /// Queues an `egui::Event` and marks the surface dirty.
    pub fn push_event(&mut self, event: Event) {
        self.pending_events.push(event);
        self.dirty = true;
    }

    /// Queues multiple `egui::Event`s and marks the surface dirty.
    pub fn push_events(&mut self, events: impl IntoIterator<Item = Event>) {
        let mut any = false;
        for ev in events {
            self.pending_events.push(ev);
            any = true;
        }
        if any {
            self.dirty = true;
        }
    }

    /// Marks the overlay dirty (e.g. when a new OCR snapshot or lookup result arrives).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Returns `true` only when input, state changes, size/DPI changes, or `egui` animations
    /// require re-rasterizing—keeping static idle frames under `<1%` CPU.
    pub fn needs_repaint(&self, logical_size: [u32; 2], pixels_per_point: f32) -> bool {
        let scale = pixels_per_point.max(0.5);
        if self.dirty
            || !self.pending_events.is_empty()
            || self.frame_number == 0
            || logical_size != self.last_logical_size
            || (scale - self.last_pixels_per_point).abs() > 1e-4
            || self.ctx.has_requested_repaint()
        {
            return true;
        }

        if self.next_repaint_delay == Duration::ZERO {
            return true;
        }

        if self.next_repaint_delay < Duration::MAX {
            return self.last_render_at.elapsed() >= self.next_repaint_delay;
        }

        false
    }

    /// Runs `ui_fn` and rasterizes ONLY when [`Self::needs_repaint`] is true.
    pub fn render_if_needed(
        &mut self,
        logical_size: [u32; 2],
        pixels_per_point: f32,
        ui_fn: impl FnMut(&Context),
    ) -> Option<RenderedFrameRef<'_>> {
        if !self.needs_repaint(logical_size, pixels_per_point) {
            return None;
        }
        Some(self.render_pass(logical_size, pixels_per_point, ui_fn))
    }

    /// Forces a single `egui` pass using queued events and rasterizes into `BGRA8`/`RGBA8`.
    pub fn render_pass(
        &mut self,
        logical_size: [u32; 2],
        pixels_per_point: f32,
        ui_fn: impl FnMut(&Context),
    ) -> RenderedFrameRef<'_> {
        let scale = pixels_per_point.max(0.5);
        let events = std::mem::take(&mut self.pending_events);
        let mut raw_input = RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(logical_size[0].max(1) as f32, logical_size[1].max(1) as f32),
            )),
            max_texture_side: Some(4096),
            time: Some(self.start_time.elapsed().as_secs_f64()),
            predicted_dt: 1.0 / 60.0,
            events,
            focused: true,
            ..Default::default()
        };
        raw_input.viewports.insert(
            ViewportId::ROOT,
            ViewportInfo {
                native_pixels_per_point: Some(scale),
                ..Default::default()
            },
        );

        self.render(raw_input, logical_size, scale, ui_fn)
    }

    /// Executes `egui::Context::run_pass` with caller-supplied `RawInput` and rasterizes `FullOutput`.
    pub fn render(
        &mut self,
        raw_input: RawInput,
        logical_size: [u32; 2],
        pixels_per_point: f32,
        mut ui_fn: impl FnMut(&Context),
    ) -> RenderedFrameRef<'_> {
        let scale = pixels_per_point.max(0.5);
        let output = self.ctx.run_pass(raw_input, |ctx| ui_fn(ctx));
        self.last_logical_size = logical_size;
        self.last_pixels_per_point = scale;
        self.render_full_output(output, logical_size, scale)
    }

    /// Rasterizes an `egui::FullOutput` (`textures_delta` + tessellated `ClippedPrimitive`s)
    /// via `tiny-skia` into both `RGBA8` (`Pixmap`) and `BGRA8`/`ARGB8888` buffers.
    pub fn render_full_output(
        &mut self,
        mut output: FullOutput,
        logical_size: [u32; 2],
        pixels_per_point: f32,
    ) -> RenderedFrameRef<'_> {
        let scale = output.pixels_per_point.max(pixels_per_point).max(0.5);
        let phys_w = ((logical_size[0].max(1) as f32) * scale).round().max(1.0) as u32;
        let phys_h = ((logical_size[1].max(1) as f32) * scale).round().max(1.0) as u32;

        if self.pixmap.width() != phys_w || self.pixmap.height() != phys_h {
            self.pixmap = Pixmap::new(phys_w, phys_h).expect("valid pixmap dimensions");
            self.bgra_buffer
                .resize((phys_w as usize) * (phys_h as usize) * 4, 0);
        }
        self.pixmap.fill(Color::TRANSPARENT);

        self.apply_textures_delta_set(&output);
        let shapes = std::mem::take(&mut output.shapes);
        let clipped_primitives = self.ctx.tessellate(shapes, scale);

        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in clipped_primitives
        {
            let clip_px = rect_to_clip_px(clip_rect, scale, phys_w, phys_h);
            if clip_px.is_empty() {
                continue;
            }
            match primitive {
                Primitive::Clear(rect) => {
                    let r_px = rect_to_clip_px(rect, scale, phys_w, phys_h).intersect(clip_px);
                    if !r_px.is_empty() {
                        if let Some(skia_rect) = tiny_skia::Rect::from_ltrb(
                            r_px.min_x as f32,
                            r_px.min_y as f32,
                            r_px.max_x as f32,
                            r_px.max_y as f32,
                        ) {
                            let paint = Paint {
                                blend_mode: BlendMode::Clear,
                                anti_alias: false,
                                ..Default::default()
                            };
                            self.pixmap
                                .fill_rect(skia_rect, &paint, Transform::identity(), None);
                        }
                    }
                }
                Primitive::Mesh(mesh) => {
                    self.rasterize_mesh(&mesh, clip_px, scale);
                }
                Primitive::Callback(_) => {}
            }
        }

        for id in &output.textures_delta.free {
            self.textures.remove(id);
        }
        output.textures_delta.clear();

        // Convert premultiplied RGBA8 in `tiny_skia::Pixmap` to BGRA8 / little-endian ARGB8888.
        let src_rgba = self.pixmap.data();
        for (src, dst) in src_rgba
            .chunks_exact(4)
            .zip(self.bgra_buffer.chunks_exact_mut(4))
        {
            dst[0] = src[2]; // B
            dst[1] = src[1]; // G
            dst[2] = src[0]; // R
            dst[3] = src[3]; // A
        }

        self.dirty = false;
        self.last_render_at = Instant::now();
        self.frame_number += 1;
        self.next_repaint_delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);

        // If egui requested an immediate repaint (e.g. animation/scroll inertia), reflect it cleanly.
        if self.ctx.has_requested_repaint() {
            self.next_repaint_delay = Duration::ZERO;
        }

        RenderedFrameRef {
            width_px: phys_w,
            height_px: phys_h,
            pixels_per_point: scale,
            rgba_bytes: self.pixmap.data(),
            bgra_bytes: &self.bgra_buffer,
            frame_number: self.frame_number,
            repaint_delay: self.next_repaint_delay,
        }
    }

    /// Returns the most recently rendered frame buffer without triggering a new egui pass.
    pub fn last_frame(&self) -> RenderedFrameRef<'_> {
        RenderedFrameRef {
            width_px: self.pixmap.width(),
            height_px: self.pixmap.height(),
            pixels_per_point: self.last_pixels_per_point,
            rgba_bytes: self.pixmap.data(),
            bgra_bytes: &self.bgra_buffer,
            frame_number: self.frame_number,
            repaint_delay: self.next_repaint_delay,
        }
    }

    fn apply_textures_delta_set(&mut self, output: &FullOutput) {
        for (id, deltas) in &output.textures_delta.set {
            for delta in deltas {
                let ImageData::Color(color_img) = &delta.image;
                let [w, h] = color_img.resolution();
                let expected_bytes = w * h * 4;
                let mut patch = Vec::with_capacity(expected_bytes);
                for c in color_img.pixels() {
                    patch.push(c.r());
                    patch.push(c.g());
                    patch.push(c.b());
                    patch.push(c.a());
                }

                if let Some([px, py]) = delta.pos {
                    if let Some(existing) = self.textures.get_mut(id) {
                        existing.options = delta.options;
                        for row in 0..h {
                            let dy = py + row;
                            if dy >= existing.height {
                                break;
                            }
                            let copy_cols = w.min(existing.width.saturating_sub(px));
                            let src_off = row * w * 4;
                            let dst_off = (dy * existing.width + px) * 4;
                            existing.rgba_premul[dst_off..dst_off + copy_cols * 4]
                                .copy_from_slice(&patch[src_off..src_off + copy_cols * 4]);
                        }
                    }
                } else {
                    self.textures.insert(
                        *id,
                        ManagedTexture {
                            width: w,
                            height: h,
                            rgba_premul: patch,
                            options: delta.options,
                        },
                    );
                }
            }
        }
    }

    fn rasterize_mesh(&mut self, mesh: &Mesh, clip_px: ClipRectPx, scale: f32) {
        if mesh.indices.len() < 3 || mesh.vertices.is_empty() {
            return;
        }

        // Fast path: axis-aligned solid quad (2 triangles, uniform color, WHITE_UV) via tiny-skia.
        if let Some((rect, color)) = try_as_solid_axis_aligned_rect(mesh, scale, clip_px) {
            let mut paint = Paint {
                blend_mode: BlendMode::SourceOver,
                anti_alias: false,
                ..Default::default()
            };
            // Convert premultiplied color back to Color32 unmultiplied? No, tiny-skia Color::from_rgba8
            // takes unmultiplied; if color is opaque or premultiplied we can use SolidColor only if
            // unmultiplied matches cleanly. For exact premultiplied sRGBA + alpha, check a == 255:
            if color[3] == 255 {
                paint.set_color_rgba8(color[0], color[1], color[2], 255);
                self.pixmap
                    .fill_rect(rect, &paint, Transform::identity(), None);
                return;
            }
        }

        let texture = self.textures.get(&mesh.texture_id);
        let tex_top_left_white = texture.is_some_and(|t| {
            t.rgba_premul.len() >= 4
                && t.rgba_premul[0] == 255
                && t.rgba_premul[1] == 255
                && t.rgba_premul[2] == 255
                && t.rgba_premul[3] == 255
        });

        let width_px = self.pixmap.width() as i32;
        let pix_data = self.pixmap.data_mut();

        for tri in mesh.indices.chunks_exact(3) {
            let i0 = tri[0] as usize;
            let i1 = tri[1] as usize;
            let i2 = tri[2] as usize;
            if i0 >= mesh.vertices.len() || i1 >= mesh.vertices.len() || i2 >= mesh.vertices.len() {
                continue;
            }
            let v0 = mesh.vertices[i0];
            let mut v1 = mesh.vertices[i1];
            let mut v2 = mesh.vertices[i2];

            let x0 = v0.pos.x * scale;
            let y0 = v0.pos.y * scale;
            let mut x1 = v1.pos.x * scale;
            let mut y1 = v1.pos.y * scale;
            let mut x2 = v2.pos.x * scale;
            let mut y2 = v2.pos.y * scale;

            let mut area = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
            if area.abs() < 1e-5 {
                continue;
            }
            if area < 0.0 {
                std::mem::swap(&mut v1, &mut v2);
                std::mem::swap(&mut x1, &mut x2);
                std::mem::swap(&mut y1, &mut y2);
                area = -area;
            }

            let min_x = x0.min(x1).min(x2).floor() as i32;
            let min_y = y0.min(y1).min(y2).floor() as i32;
            let max_x = x0.max(x1).max(x2).ceil() as i32;
            let max_y = y0.max(y1).max(y2).ceil() as i32;

            let start_x = min_x.max(clip_px.min_x);
            let start_y = min_y.max(clip_px.min_y);
            let end_x = max_x.min(clip_px.max_x);
            let end_y = max_y.min(clip_px.max_y);
            if start_x >= end_x || start_y >= end_y {
                continue;
            }

            let untextured = tex_top_left_white
                && v0.uv.distance_sq(WHITE_UV) < 1e-8
                && v1.uv.distance_sq(WHITE_UV) < 1e-8
                && v2.uv.distance_sq(WHITE_UV) < 1e-8;

            let inv_area = 1.0 / area;

            let tl0 = is_top_left_edge(x1, y1, x2, y2);
            let tl1 = is_top_left_edge(x2, y2, x0, y0);
            let tl2 = is_top_left_edge(x0, y0, x1, y1);

            let c0 = color32_to_f32(v0.color);
            let c1 = color32_to_f32(v1.color);
            let c2 = color32_to_f32(v2.color);

            let dx12 = x2 - x1;
            let dy12 = y2 - y1;
            let dx20 = x0 - x2;
            let dy20 = y0 - y2;
            let dx01 = x1 - x0;
            let dy01 = y1 - y0;

            for py in start_y..end_y {
                let cy = (py as f32) + 0.5;
                let row_off = (py * width_px) as usize;
                for px in start_x..end_x {
                    let cx = (px as f32) + 0.5;

                    let e0 = dx12 * (cy - y1) - dy12 * (cx - x1);
                    let e1 = dx20 * (cy - y2) - dy20 * (cx - x2);
                    let e2 = dx01 * (cy - y0) - dy01 * (cx - x0);

                    let inside = (e0 > 0.0 || (tl0 && e0 >= 0.0))
                        && (e1 > 0.0 || (tl1 && e1 >= 0.0))
                        && (e2 > 0.0 || (tl2 && e2 >= 0.0));
                    if !inside {
                        continue;
                    }

                    let l0 = (e0 * inv_area).clamp(0.0, 1.0);
                    let l1 = (e1 * inv_area).clamp(0.0, 1.0);
                    let l2 = (e2 * inv_area).clamp(0.0, 1.0);

                    let mut sr = c0[0] * l0 + c1[0] * l1 + c2[0] * l2;
                    let mut sg = c0[1] * l0 + c1[1] * l1 + c2[1] * l2;
                    let mut sb = c0[2] * l0 + c1[2] * l1 + c2[2] * l2;
                    let mut sa = c0[3] * l0 + c1[3] * l1 + c2[3] * l2;

                    if !untextured {
                        if let Some(tex) = texture {
                            let u = v0.uv.x * l0 + v1.uv.x * l1 + v2.uv.x * l2;
                            let v = v0.uv.y * l0 + v1.uv.y * l1 + v2.uv.y * l2;
                            let ts = tex.sample(u, v);
                            sr *= ts[0];
                            sg *= ts[1];
                            sb *= ts[2];
                            sa *= ts[3];
                        }
                    }

                    if sr <= 0.0 && sg <= 0.0 && sb <= 0.0 && sa <= 0.0 {
                        continue;
                    }

                    let idx = (row_off + px as usize) * 4;
                    let inv_sa = 1.0 - sa;
                    let dr = pix_data[idx] as f32 / 255.0;
                    let dg = pix_data[idx + 1] as f32 / 255.0;
                    let db = pix_data[idx + 2] as f32 / 255.0;
                    let da = pix_data[idx + 3] as f32 / 255.0;

                    let out_r = (sr + dr * inv_sa).clamp(0.0, 1.0);
                    let out_g = (sg + dg * inv_sa).clamp(0.0, 1.0);
                    let out_b = (sb + db * inv_sa).clamp(0.0, 1.0);
                    let out_a = (sa + da * inv_sa).clamp(0.0, 1.0);

                    pix_data[idx] = (out_r * 255.0 + 0.5) as u8;
                    pix_data[idx + 1] = (out_g * 255.0 + 0.5) as u8;
                    pix_data[idx + 2] = (out_b * 255.0 + 0.5) as u8;
                    pix_data[idx + 3] = (out_a * 255.0 + 0.5) as u8;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ClipRectPx {
    min_x: i32,
    min_y: i32,
    max_x: i32,
    max_y: i32,
}

impl ClipRectPx {
    fn is_empty(self) -> bool {
        self.min_x >= self.max_x || self.min_y >= self.max_y
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.max(other.min_x),
            min_y: self.min_y.max(other.min_y),
            max_x: self.max_x.min(other.max_x),
            max_y: self.max_y.min(other.max_y),
        }
    }
}

fn rect_to_clip_px(rect: Rect, scale: f32, phys_w: u32, phys_h: u32) -> ClipRectPx {
    if !rect.is_positive() {
        return ClipRectPx {
            min_x: 0,
            min_y: 0,
            max_x: 0,
            max_y: 0,
        };
    }
    ClipRectPx {
        min_x: (rect.min.x * scale).floor().clamp(0.0, phys_w as f32) as i32,
        min_y: (rect.min.y * scale).floor().clamp(0.0, phys_h as f32) as i32,
        max_x: (rect.max.x * scale).ceil().clamp(0.0, phys_w as f32) as i32,
        max_y: (rect.max.y * scale).ceil().clamp(0.0, phys_h as f32) as i32,
    }
}

#[inline]
fn is_top_left_edge(ax: f32, ay: f32, bx: f32, by: f32) -> bool {
    let dy = by - ay;
    let dx = bx - ax;
    dy < -1e-5 || (dy.abs() <= 1e-5 && dx > 0.0)
}

#[inline]
fn color32_to_f32(c: egui::Color32) -> [f32; 4] {
    [
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
        c.a() as f32 / 255.0,
    ]
}

fn try_as_solid_axis_aligned_rect(
    mesh: &Mesh,
    scale: f32,
    clip_px: ClipRectPx,
) -> Option<(tiny_skia::Rect, [u8; 4])> {
    if mesh.vertices.len() != 4 || mesh.indices.len() != 6 {
        return None;
    }
    let c0 = mesh.vertices[0].color;
    if mesh
        .vertices
        .iter()
        .any(|v| v.color != c0 || v.uv.distance_sq(WHITE_UV) > 1e-8)
    {
        return None;
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for v in &mesh.vertices {
        let px = v.pos.x * scale;
        let py = v.pos.y * scale;
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }

    let axis_aligned = mesh.vertices.iter().all(|v| {
        let px = v.pos.x * scale;
        let py = v.pos.y * scale;
        ((px - min_x).abs() < 1e-3 || (px - max_x).abs() < 1e-3)
            && ((py - min_y).abs() < 1e-3 || (py - max_y).abs() < 1e-3)
    });
    if !axis_aligned {
        return None;
    }

    let l = min_x.max(clip_px.min_x as f32);
    let t = min_y.max(clip_px.min_y as f32);
    let r = max_x.min(clip_px.max_x as f32);
    let b = max_y.min(clip_px.max_y as f32);
    let skia_rect = tiny_skia::Rect::from_ltrb(l, t, r, b)?;
    Some((skia_rect, [c0.r(), c0.g(), c0.b(), c0.a()]))
}

/// Generates a Dual-Coding Cloze screenshot copy where ONLY the `target_bbox_norm` region
/// is blurred and frosted using `tiny-skia` so the answer cannot be read directly from the game crop.
pub fn blur_target_region_rgba(
    rgba_unmultiplied: &[u8],
    width: u32,
    height: u32,
    target_bbox_norm: Option<NormalizedRect>,
) -> Vec<u8> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba_unmultiplied.len() < expected {
        return rgba_unmultiplied.to_vec();
    }

    let Some(bbox) = target_bbox_norm else {
        return rgba_unmultiplied[..expected].to_vec();
    };
    let rect_px = bbox.to_physical(width, height);
    if rect_px.w == 0 || rect_px.h == 0 {
        return rgba_unmultiplied[..expected].to_vec();
    }

    let pad = 4_i32;
    let x0 = (rect_px.x - pad).max(0) as u32;
    let y0 = (rect_px.y - pad).max(0) as u32;
    let x1 = (rect_px.x + rect_px.w as i32 + pad).min(width as i32) as u32;
    let y1 = (rect_px.y + rect_px.h as i32 + pad).min(height as i32) as u32;
    if x0 >= x1 || y0 >= y1 {
        return rgba_unmultiplied[..expected].to_vec();
    }

    let mut out = rgba_unmultiplied[..expected].to_vec();
    let region_w = (x1 - x0) as usize;
    let region_h = (y1 - y0) as usize;
    let mut scratch = vec![0u8; region_w * region_h * 4];
    for ry in 0..region_h {
        let src_off = (((y0 as usize + ry) * (width as usize)) + (x0 as usize)) * 4;
        let dst_off = ry * region_w * 4;
        scratch[dst_off..dst_off + region_w * 4]
            .copy_from_slice(&out[src_off..src_off + region_w * 4]);
    }

    // 3-pass separable box blur (radius 6) inside the target region approximates a strong Gaussian blur.
    box_blur_region(&mut scratch, region_w, region_h, 6, 3);

    // Composite frosted mask over the blurred target box using `tiny-skia::Pixmap`.
    if let Some(mut pix) = Pixmap::new(width, height) {
        for (dst, src) in pix.data_mut().chunks_exact_mut(4).zip(out.chunks_exact(4)) {
            let a = src[3] as u16;
            dst[0] = ((src[0] as u16 * a + 127) / 255) as u8;
            dst[1] = ((src[1] as u16 * a + 127) / 255) as u8;
            dst[2] = ((src[2] as u16 * a + 127) / 255) as u8;
            dst[3] = src[3];
        }

        for ry in 0..region_h {
            let dst_off = (((y0 as usize + ry) * (width as usize)) + (x0 as usize)) * 4;
            let src_off = ry * region_w * 4;
            for rx in 0..region_w {
                let s = &scratch[src_off + rx * 4..src_off + rx * 4 + 4];
                let d = &mut pix.data_mut()[dst_off + rx * 4..dst_off + rx * 4 + 4];
                let a = s[3] as u16;
                d[0] = ((s[0] as u16 * a + 127) / 255) as u8;
                d[1] = ((s[1] as u16 * a + 127) / 255) as u8;
                d[2] = ((s[2] as u16 * a + 127) / 255) as u8;
                d[3] = s[3];
            }
        }

        if let Some(skia_rect) =
            tiny_skia::Rect::from_ltrb(x0 as f32, y0 as f32, x1 as f32, y1 as f32)
        {
            let mut scrim = Paint::default();
            scrim.set_color_rgba8(24, 30, 44, 150);
            pix.fill_rect(skia_rect, &scrim, Transform::identity(), None);

            let mut pb = PathBuilder::new();
            pb.push_rect(skia_rect);
            if let Some(path) = pb.finish() {
                let mut stroke_paint = Paint::default();
                stroke_paint.set_color_rgba8(245, 158, 11, 210);
                let stroke = Stroke {
                    width: 1.5,
                    ..Default::default()
                };
                pix.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), None);
            }
        }

        // Convert premultiplied Pixmap back to unmultiplied RGBA for `egui::ColorImage`.
        for (dst, src) in out.chunks_exact_mut(4).zip(pix.pixels()) {
            let unmul = src.demultiply();
            dst[0] = unmul.red();
            dst[1] = unmul.green();
            dst[2] = unmul.blue();
            dst[3] = unmul.alpha();
        }
    }

    out
}

fn box_blur_region(buf: &mut [u8], w: usize, h: usize, radius: usize, passes: usize) {
    if w == 0 || h == 0 || radius == 0 {
        return;
    }
    let mut tmp = vec![0u8; buf.len()];
    let r = radius as isize;
    for _ in 0..passes {
        // Horizontal pass
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0u32; 4];
                let mut count = 0u32;
                for dx in -r..=r {
                    let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                    let off = (y * w + sx) * 4;
                    acc[0] += buf[off] as u32;
                    acc[1] += buf[off + 1] as u32;
                    acc[2] += buf[off + 2] as u32;
                    acc[3] += buf[off + 3] as u32;
                    count += 1;
                }
                let dst = (y * w + x) * 4;
                tmp[dst] = (acc[0] / count) as u8;
                tmp[dst + 1] = (acc[1] / count) as u8;
                tmp[dst + 2] = (acc[2] / count) as u8;
                tmp[dst + 3] = (acc[3] / count) as u8;
            }
        }
        // Vertical pass
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0u32; 4];
                let mut count = 0u32;
                for dy in -r..=r {
                    let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                    let off = (sy * w + x) * 4;
                    acc[0] += tmp[off] as u32;
                    acc[1] += tmp[off + 1] as u32;
                    acc[2] += tmp[off + 2] as u32;
                    acc[3] += tmp[off + 3] as u32;
                    count += 1;
                }
                let dst = (y * w + x) * 4;
                buf[dst] = (acc[0] / count) as u8;
                buf[dst + 1] = (acc[1] / count) as u8;
                buf[dst + 2] = (acc[2] / count) as u8;
                buf[dst + 3] = (acc[3] / count) as u8;
            }
        }
    }
}
