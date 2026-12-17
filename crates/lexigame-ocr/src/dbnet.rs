//! Native Rust PP-OCR DBNet (Differentiable Binarization) preprocessing and
//! probability-map box extraction + polygon unclipping.

use image::{GrayImage, Luma, RgbImage};
use imageproc::contours::{find_contours, BorderType};
use imageproc::distance_transform::Norm;
use imageproc::geometry::min_area_rect;
use imageproc::morphology::dilate;
use ndarray::{Array4, ArrayViewD};
use serde::{Deserialize, Serialize};

use crate::preprocess::resize_rgb_fir;
use fast_image_resize::{FilterType, ResizeAlg};
use lexigame_types::Result;

/// Configuration parameters for DBNet text line detection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DbNetConfig {
    /// Probability map binarization threshold (default `0.3`).
    pub thresh: f32,
    /// Minimum mean probability score inside a candidate contour (default `0.5`).
    pub box_thresh: f32,
    /// Maximum number of candidate boxes returned per frame (default `1000`).
    pub max_candidates: usize,
    /// Polygon outward unclipping ratio `D = area * ratio / perimeter` (default `1.5`).
    pub unclip_ratio: f32,
    /// Minimum side length in pixels after unclipping (default `3.0`).
    pub min_size: f32,
    /// Maximum side length passed to DBNet (default `960`).
    pub max_side_len: u32,
    /// Whether to apply 3x3 binary dilation on the thresholded mask before contour extraction.
    pub dilate_mask: bool,
    /// Channel order expected by the DBNet ONNX graph (`true` = BGR for standard PaddleOCR exports).
    pub use_bgr: bool,
}

impl Default for DbNetConfig {
    fn default() -> Self {
        Self {
            thresh: 0.3,
            box_thresh: 0.5,
            max_candidates: 1000,
            unclip_ratio: 1.5,
            min_size: 3.0,
            max_side_len: 960,
            dilate_mask: true,
            use_bgr: true,
        }
    }
}

/// Prepared NCHW tensor for DBNet ONNX inference plus coordinate scale factors.
#[derive(Debug, Clone)]
pub struct DbNetInput {
    pub tensor: Array4<f32>,
    pub resized_w: u32,
    pub resized_h: u32,
    pub src_w: u32,
    pub src_h: u32,
}

/// Single detected text line polygon & axis-aligned bounding box in preprocessed image pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetectedLineBox {
    /// Ordered clockwise `[top_left, top_right, bottom_right, bottom_left]` coordinates.
    pub quad: [(f32, f32); 4],
    /// Tight axis-aligned `(x, y, w, h)` bounding box in preprocessed image pixels.
    pub axis_bbox: (f32, f32, f32, f32),
    /// Mean DBNet probability score inside the contour region.
    pub score: f32,
}

/// Prepares an `[1, 3, H_pad, W_pad]` normalized tensor (multiples of 32) for DBNet inference.
pub fn prepare_dbnet_input(rgb: &RgbImage, config: &DbNetConfig) -> Result<DbNetInput> {
    let (src_w, src_h) = rgb.dimensions();
    let max_dim = src_w.max(src_h).max(1);
    let scale = if max_dim > config.max_side_len {
        (config.max_side_len as f32) / (max_dim as f32)
    } else {
        1.0
    };

    let mut target_w = ((src_w as f32) * scale).round().max(32.0) as u32;
    let mut target_h = ((src_h as f32) * scale).round().max(32.0) as u32;
    target_w = target_w.div_ceil(32) * 32;
    target_h = target_h.div_ceil(32) * 32;

    let resized = if target_w == src_w && target_h == src_h {
        rgb.clone()
    } else {
        resize_rgb_fir(
            rgb,
            target_w,
            target_h,
            ResizeAlg::Convolution(FilterType::Bilinear),
        )?
    };

    // Standard PaddleOCR ImageNet normalization: mean [0.485, 0.456, 0.406], std [0.229, 0.224, 0.225] (RGB).
    const MEAN_RGB: [f32; 3] = [0.485, 0.456, 0.406];
    const STD_RGB: [f32; 3] = [0.229, 0.224, 0.225];

    let hu = target_h as usize;
    let wu = target_w as usize;
    let mut data = vec![0.0_f32; 3 * hu * wu];
    let raw = resized.as_raw();

    for y in 0..hu {
        for x in 0..wu {
            let src_idx = (y * wu + x) * 3;
            let r = (raw[src_idx] as f32 / 255.0 - MEAN_RGB[0]) / STD_RGB[0];
            let g = (raw[src_idx + 1] as f32 / 255.0 - MEAN_RGB[1]) / STD_RGB[1];
            let b = (raw[src_idx + 2] as f32 / 255.0 - MEAN_RGB[2]) / STD_RGB[2];

            let plane_idx = y * wu + x;
            if config.use_bgr {
                data[plane_idx] = b;
                data[hu * wu + plane_idx] = g;
                data[2 * hu * wu + plane_idx] = r;
            } else {
                data[plane_idx] = r;
                data[hu * wu + plane_idx] = g;
                data[2 * hu * wu + plane_idx] = b;
            }
        }
    }

    let tensor = Array4::from_shape_vec((1, 3, hu, wu), data)
        .expect("DbNetInput shape matches allocated buffer");

    Ok(DbNetInput {
        tensor,
        resized_w: target_w,
        resized_h: target_h,
        src_w,
        src_h,
    })
}

/// Extracts and unclips text line bounding boxes from a DBNet probability map tensor
/// (`[1, 1, H, W]`, `[1, H, W]`, or `[H, W]`).
pub fn extract_dbnet_boxes(
    prob_tensor: ArrayViewD<'_, f32>,
    src_w: u32,
    src_h: u32,
    config: &DbNetConfig,
) -> Vec<DetectedLineBox> {
    let shape = prob_tensor.shape();
    let (map_h, map_w, slice) = match shape {
        [1, 1, h, w] | [1, h, w] | [h, w] => {
            if let Some(s) = prob_tensor.as_slice() {
                (*h, *w, s.to_vec())
            } else {
                let owned: Vec<f32> = prob_tensor.iter().copied().collect();
                (*h, *w, owned)
            }
        }
        _ => return Vec::new(),
    };

    if map_w == 0 || map_h == 0 || slice.len() < map_w * map_h || src_w == 0 || src_h == 0 {
        return Vec::new();
    }

    let mut binary = GrayImage::new(map_w as u32, map_h as u32);
    for y in 0..map_h {
        let row_off = y * map_w;
        for x in 0..map_w {
            let val = if slice[row_off + x] > config.thresh {
                255_u8
            } else {
                0_u8
            };
            binary.put_pixel(x as u32, y as u32, Luma([val]));
        }
    }

    if config.dilate_mask {
        binary = dilate(&binary, Norm::LInf, 1);
    }

    let contours = find_contours::<i32>(&binary);
    let sx = (src_w as f32) / (map_w as f32);
    let sy = (src_h as f32) / (map_h as f32);

    let mut results = Vec::new();
    for contour in contours
        .into_iter()
        .filter(|c| c.border_type == BorderType::Outer)
        .take(config.max_candidates)
    {
        if contour.points.len() < 3 {
            continue;
        }

        // Deduplicate consecutive identical border points before calling min_area_rect.
        let mut pts = Vec::with_capacity(contour.points.len());
        for p in contour.points {
            if pts.last().copied() != Some(p) {
                pts.push(p);
            }
        }
        if pts.len() < 3 {
            continue;
        }

        let (min_x, min_y, max_x, max_y) = pts.iter().fold(
            (i32::MAX, i32::MAX, i32::MIN, i32::MIN),
            |(x0, y0, x1, y1), p| (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y)),
        );
        if max_x <= min_x || max_y <= min_y {
            continue;
        }

        let score = mean_prob_in_bbox(&slice, map_w, map_h, min_x, min_y, max_x, max_y);
        if score < config.box_thresh {
            continue;
        }

        let raw_rect = min_area_rect(&pts);
        let quad_f32: [(f32, f32); 4] = [
            (raw_rect[0].x as f32, raw_rect[0].y as f32),
            (raw_rect[1].x as f32, raw_rect[1].y as f32),
            (raw_rect[2].x as f32, raw_rect[2].y as f32),
            (raw_rect[3].x as f32, raw_rect[3].y as f32),
        ];
        let ordered = order_quad_clockwise(quad_f32);
        let (area, perim) = quad_area_and_perimeter(&ordered);
        if area <= 0.0 || perim <= 0.0 {
            continue;
        }

        let unclip_dist = (area * config.unclip_ratio) / perim;
        let unclipped = unclip_convex_quad(&ordered, unclip_dist);

        // Scale to source image pixels and clamp.
        let mut scaled_quad = [(0.0_f32, 0.0_f32); 4];
        let mut qx0 = f32::MAX;
        let mut qy0 = f32::MAX;
        let mut qx1 = f32::MIN;
        let mut qy1 = f32::MIN;
        for (i, &(px, py)) in unclipped.iter().enumerate() {
            let nx = (px * sx).clamp(0.0, src_w as f32);
            let ny = (py * sy).clamp(0.0, src_h as f32);
            scaled_quad[i] = (nx, ny);
            qx0 = qx0.min(nx);
            qy0 = qy0.min(ny);
            qx1 = qx1.max(nx);
            qy1 = qy1.max(ny);
        }

        let bw = (qx1 - qx0).max(0.0);
        let bh = (qy1 - qy0).max(0.0);
        if bw.min(bh) < config.min_size {
            continue;
        }

        results.push(DetectedLineBox {
            quad: scaled_quad,
            axis_bbox: (qx0, qy0, bw, bh),
            score,
        });
    }

    results.sort_by(|a, b| {
        a.axis_bbox
            .1
            .total_cmp(&b.axis_bbox.1)
            .then_with(|| a.axis_bbox.0.total_cmp(&b.axis_bbox.0))
    });
    results
}

fn mean_prob_in_bbox(
    prob: &[f32],
    w: usize,
    h: usize,
    min_x: i32,
    min_y: i32,
    max_x: i32,
    max_y: i32,
) -> f32 {
    let x0 = (min_x.max(0) as usize).min(w.saturating_sub(1));
    let y0 = (min_y.max(0) as usize).min(h.saturating_sub(1));
    let x1 = ((max_x + 1).max(0) as usize).min(w);
    let y1 = ((max_y + 1).max(0) as usize).min(h);
    let mut sum = 0.0_f64;
    let mut cnt = 0_usize;
    for y in y0..y1 {
        let row_off = y * w;
        for x in x0..x1 {
            sum += prob[row_off + x] as f64;
            cnt += 1;
        }
    }
    if cnt == 0 {
        0.0
    } else {
        (sum / cnt as f64) as f32
    }
}

/// Orders 4 quad points clockwise in screen coordinates (Y-down): `[tl, tr, br, bl]`.
pub fn order_quad_clockwise(pts: [(f32, f32); 4]) -> [(f32, f32); 4] {
    let mut by_x = pts;
    by_x.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

    let (tl, bl) = if by_x[0].1 <= by_x[1].1 {
        (by_x[0], by_x[1])
    } else {
        (by_x[1], by_x[0])
    };
    let (tr, br) = if by_x[2].1 <= by_x[3].1 {
        (by_x[2], by_x[3])
    } else {
        (by_x[3], by_x[2])
    };
    [tl, tr, br, bl]
}

fn quad_area_and_perimeter(q: &[(f32, f32); 4]) -> (f32, f32) {
    let mut area2 = 0.0_f32;
    let mut perim = 0.0_f32;
    for i in 0..4 {
        let j = (i + 1) % 4;
        area2 += q[i].0 * q[j].1 - q[j].0 * q[i].1;
        let dx = q[j].0 - q[i].0;
        let dy = q[j].1 - q[i].1;
        perim += (dx * dx + dy * dy).sqrt();
    }
    (0.5 * area2.abs(), perim)
}

/// Expands a clockwise convex quad `[tl, tr, br, bl]` outward by `distance` pixels
/// along edge normals (pure-Rust Clipper-equivalent unclipping without `clipper2-rust`).
pub fn unclip_convex_quad(q: &[(f32, f32); 4], distance: f32) -> [(f32, f32); 4] {
    if distance <= 0.0 {
        return *q;
    }

    // Determine winding sign in screen coords (Y down): positive shoelace means clockwise.
    let mut signed_area2 = 0.0_f32;
    for i in 0..4 {
        let j = (i + 1) % 4;
        signed_area2 += q[i].0 * q[j].1 - q[j].0 * q[i].1;
    }
    let cw_sign = if signed_area2 >= 0.0 {
        1.0_f32
    } else {
        -1.0_f32
    };

    // Offset line representation: nx*x + ny*y = c.
    let mut lines = [(0.0_f32, 0.0_f32, 0.0_f32); 4];
    for i in 0..4 {
        let p0 = q[i];
        let p1 = q[(i + 1) % 4];
        let dx = p1.0 - p0.0;
        let dy = p1.1 - p0.1;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-5 {
            return expand_radially(q, distance);
        }
        // In screen coords (x right, y down), for clockwise edge (dx, dy), outward normal is (dy, -dx).
        let nx = cw_sign * (dy / len);
        let ny = cw_sign * (-dx / len);
        let c = nx * p0.0 + ny * p0.1 + distance;
        lines[i] = (nx, ny, c);
    }

    let mut out = [(0.0_f32, 0.0_f32); 4];
    for i in 0..4 {
        let prev_line = lines[(i + 3) % 4];
        let curr_line = lines[i];
        let det = prev_line.0 * curr_line.1 - curr_line.0 * prev_line.1;
        if det.abs() < 1e-4 {
            return expand_radially(q, distance);
        }
        let ix = (prev_line.2 * curr_line.1 - curr_line.2 * prev_line.1) / det;
        let iy = (prev_line.0 * curr_line.2 - curr_line.0 * prev_line.2) / det;
        out[i] = (ix, iy);
    }
    out
}

fn expand_radially(q: &[(f32, f32); 4], distance: f32) -> [(f32, f32); 4] {
    let cx = (q[0].0 + q[1].0 + q[2].0 + q[3].0) * 0.25;
    let cy = (q[0].1 + q[1].1 + q[2].1 + q[3].1) * 0.25;
    let mut out = [(0.0_f32, 0.0_f32); 4];
    for (i, &(x, y)) in q.iter().enumerate() {
        let dx = x - cx;
        let dy = y - cy;
        let len = (dx * dx + dy * dy).sqrt().max(1e-5);
        out[i] = (x + (dx / len) * distance, y + (dy / len) * distance);
    }
    out
}
