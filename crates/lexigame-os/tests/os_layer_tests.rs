use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

use lexigame_os::audio::{
    build_cli_tts_args, probe_first_cli_player_with, probe_first_cli_tts_with, BinaryProbe,
    CliPlayerKind, LinuxCliAudioSink,
};
use lexigame_os::capabilities::{
    parse_gnome_shell_major, select_capture_route, select_hotkey_route, CaptureRoute, HotkeyRoute,
    RuntimeEnvironmentProbe,
};
#[cfg(unix)]
use lexigame_os::ipc::{
    decode_ctl_action, decode_ctl_command, encode_ctl_action, encode_ctl_command, CtlCommand,
};
use lexigame_os::overlay_state::{
    filter_text_input, fractional_scale_to_factor, keysym_to_code_and_text, round_physical_extent,
    wayland_button_to_index, win32_vk_to_code, x11_button_to_index, KeyboardFocusPolicy,
    LayerEdgeAnchor, OverlayCommand, OverlayWindowState, COLLAPSED_PILL_SIZE_LOG,
    MINI_HUD_SIZE_LOG,
};
use lexigame_os::pipewire_bridge::{
    decode_shm_ring_latest, encode_bridge_frame, read_bridge_frame_async, read_bridge_frame_sync,
    PipeWireFrame, SHM_FILE_HEADER_LEN, SHM_RING_MAGIC, SHM_RING_VERSION, SHM_SLOT_HEADER_LEN,
};
use lexigame_os::pixel::{
    apply_self_exclusion_mask, crop_bgra8, hdr_fp16_scrgb_to_bgra8, r10g10b10a2_to_bgra8,
    rect_intersection, rgba8_to_premultiplied_argb8888, rgba8_to_softbuffer_u32,
};
#[cfg(unix)]
use lexigame_os::HotkeyAction;
use lexigame_os::{
    create_capture_backend, create_hotkey_router, create_overlay, stub_capabilities, AudioSink,
    CaptureBackend, CaptureFrame, DockEdge, DockState, HeadlessCaptureBackend, HeadlessOverlay,
    NormalizedRect, OverlayConfig, OverlayInputEvent, OverlayMode, PlatformOverlay, ScreenRectPx,
    SessionType, SourceMode, APP_ID,
};
use parking_lot::Mutex;

struct MockProbe {
    bins: HashMap<String, PathBuf>,
}

impl MockProbe {
    fn from_names(names: &[&str]) -> Self {
        let mut bins = HashMap::new();
        for &n in names {
            bins.insert(n.to_string(), PathBuf::from(format!("/usr/bin/{n}")));
        }
        Self { bins }
    }
}

impl BinaryProbe for MockProbe {
    fn find_binary(&self, name: &str) -> Option<PathBuf> {
        self.bins.get(name).cloned()
    }
}

#[test]
fn capability_matrix_covers_kde_gnome_x11_windows_and_headless() {
    // 1. KDE Plasma Wayland (zwlr_layer_shell_v1 present + ScreenCast + pw bridge)
    let kde = RuntimeEnvironmentProbe {
        os: "linux".into(),
        wayland_display: Some("wayland-1".into()),
        x11_display: Some(":0".into()),
        xdg_session_type: Some("wayland".into()),
        xdg_current_desktop: Some("KDE".into()),
        force_xwayland: false,
        has_wlr_layer_shell: true,
        gnome_shell_major_version: None,
        has_screencast_portal: true,
        has_global_shortcuts_portal: true,
        has_pw_bridge: true,
        windows_build_number: None,
        uipi_elevated_warning: false,
        has_native_audio: false,
        available_audio_cli: Some("pw-play".into()),
    }
    .resolve_capabilities();
    assert_eq!(kde.session_type, SessionType::WaylandLayerShell);
    assert!(kde.supports_noactivate);
    assert!(kde.supports_click_through);
    assert!(kde.supports_self_exclusion);
    assert_eq!(kde.capture_backend, "ashpd_screencast_pw_bridge");
    assert_eq!(kde.hotkey_backend, "ashpd_global_shortcuts+uds");
    assert_eq!(kde.audio_backend, "linux_cli:pw-play");
    assert_eq!(
        select_capture_route(&kde),
        CaptureRoute::WaylandPortalPipeWire
    );
    assert_eq!(select_hotkey_route(&kde), HotkeyRoute::WaylandPortalAndUds);

    // 2. GNOME Mutter < 48 (no wlr-layer-shell, GlobalShortcuts falls back to uds_ctl)
    let gnome46 = RuntimeEnvironmentProbe {
        os: "linux".into(),
        wayland_display: Some("wayland-0".into()),
        x11_display: Some(":0".into()),
        xdg_session_type: Some("wayland".into()),
        xdg_current_desktop: Some("GNOME".into()),
        force_xwayland: false,
        has_wlr_layer_shell: false,
        gnome_shell_major_version: Some(46),
        has_screencast_portal: true,
        has_global_shortcuts_portal: true,
        has_pw_bridge: true,
        windows_build_number: None,
        uipi_elevated_warning: false,
        has_native_audio: false,
        available_audio_cli: Some("paplay".into()),
    }
    .resolve_capabilities();
    assert_eq!(gnome46.session_type, SessionType::WaylandXdg);
    assert!(!gnome46.supports_noactivate);
    assert!(!gnome46.supports_click_through);
    assert_eq!(gnome46.hotkey_backend, "uds_ctl");
    assert_eq!(select_hotkey_route(&gnome46), HotkeyRoute::IpcOnly);

    // 3. GNOME 48+ gains GlobalShortcuts portal while staying WaylandXdg
    let gnome48 = RuntimeEnvironmentProbe {
        gnome_shell_major_version: Some(48),
        ..RuntimeEnvironmentProbe {
            os: "linux".into(),
            wayland_display: Some("wayland-0".into()),
            x11_display: None,
            xdg_session_type: Some("wayland".into()),
            xdg_current_desktop: Some("GNOME".into()),
            force_xwayland: false,
            has_wlr_layer_shell: false,
            gnome_shell_major_version: Some(48),
            has_screencast_portal: true,
            has_global_shortcuts_portal: true,
            has_pw_bridge: true,
            windows_build_number: None,
            uipi_elevated_warning: false,
            has_native_audio: false,
            available_audio_cli: None,
        }
    }
    .resolve_capabilities();
    assert_eq!(gnome48.session_type, SessionType::WaylandXdg);
    assert_eq!(gnome48.hotkey_backend, "ashpd_global_shortcuts+uds");
    assert_eq!(parse_gnome_shell_major("GNOME Shell 48.3"), Some(48));

    // 4. Opt-in --xwayland on Wayland routes to X11
    let xwayland = RuntimeEnvironmentProbe {
        os: "linux".into(),
        wayland_display: Some("wayland-1".into()),
        x11_display: Some(":0".into()),
        xdg_session_type: Some("wayland".into()),
        xdg_current_desktop: Some("GNOME".into()),
        force_xwayland: true,
        has_wlr_layer_shell: false,
        gnome_shell_major_version: Some(46),
        has_screencast_portal: true,
        has_global_shortcuts_portal: false,
        has_pw_bridge: true,
        windows_build_number: None,
        uipi_elevated_warning: false,
        has_native_audio: false,
        available_audio_cli: Some("aplay".into()),
    }
    .resolve_capabilities();
    assert_eq!(xwayland.session_type, SessionType::X11);
    assert!(xwayland.supports_noactivate);
    assert!(xwayland.supports_click_through);
    assert_eq!(xwayland.capture_backend, "x11rb_xshm");
    assert_eq!(select_capture_route(&xwayland), CaptureRoute::X11Shm);
    assert_eq!(select_hotkey_route(&xwayland), HotkeyRoute::X11AndUds);

    // 5. Windows 10 < 19041 vs >= 19041 WDA_EXCLUDEFROMCAPTURE gating
    let win_old = RuntimeEnvironmentProbe {
        windows_build_number: Some(18363),
        uipi_elevated_warning: true,
        has_native_audio: true,
        ..RuntimeEnvironmentProbe::headless("windows")
    }
    .resolve_capabilities();
    assert_eq!(win_old.session_type, SessionType::Win32);
    assert!(!win_old.supports_self_exclusion);
    assert!(win_old.uipi_elevated_warning);
    assert_eq!(win_old.audio_backend, "rodio_cpal_wasapi");

    let win_new = RuntimeEnvironmentProbe {
        windows_build_number: Some(19041),
        uipi_elevated_warning: false,
        has_native_audio: true,
        ..RuntimeEnvironmentProbe::headless("windows")
    }
    .resolve_capabilities();
    assert_eq!(win_new.session_type, SessionType::Win32);
    assert!(win_new.supports_self_exclusion);
    assert_eq!(select_capture_route(&win_new), CaptureRoute::WindowsDxgiWgc);
    assert_eq!(
        select_hotkey_route(&win_new),
        HotkeyRoute::WindowsHotKeyAndPipe
    );

    // 6. Headless fallback & factory wiring
    let headless = RuntimeEnvironmentProbe::headless("linux").resolve_capabilities();
    assert_eq!(headless.session_type, SessionType::Headless);
    assert_eq!(select_capture_route(&headless), CaptureRoute::Headless);
    assert_eq!(select_hotkey_route(&headless), HotkeyRoute::IpcOnly);

    let shared_rect = Arc::new(Mutex::new(None));
    let mut overlay = create_overlay(
        headless.clone(),
        OverlayConfig::default(),
        Some(Arc::clone(&shared_rect)),
    )
    .expect("headless overlay");
    overlay
        .present_rgba(2, 2, &[255; 16])
        .expect("present valid rgba");
    let _cap = create_capture_backend(&headless, None, 1.0, shared_rect);
    let _hk = create_hotkey_router(&headless);
    assert_eq!(stub_capabilities().session_type, SessionType::Headless);
}

#[test]
fn fractional_dpi_and_overlay_state_transitions() {
    assert!((fractional_scale_to_factor(120) - 1.0).abs() < 1e-6);
    assert!((fractional_scale_to_factor(180) - 1.5).abs() < 1e-6);
    assert!((fractional_scale_to_factor(240) - 2.0).abs() < 1e-6);
    assert_eq!(round_physical_extent(400, 540, 1.5), (600, 810));
    assert_eq!(round_physical_extent(361, 97, 1.25), (451, 121));

    // KDE Wayland layer-shell lifecycle
    let mut wl = OverlayWindowState::new(SessionType::WaylandLayerShell, OverlayConfig::default());
    wl.set_monitor_geometry_log((0, 0), (1280, 720));
    wl.set_fractional_scale_120(180); // 1.5x (eDP-1 host setup)
    assert_eq!(wl.effective_physical_size(), (600, 810));

    let init_cmds = wl.take_commands();
    assert!(init_cmds.contains(&OverlayCommand::WaylandLayerSetLayerOverlay));
    assert!(init_cmds.contains(&OverlayCommand::WaylandLayerSetExclusiveZone(-1)));
    assert!(init_cmds.contains(&OverlayCommand::WaylandLayerSetAnchor(
        LayerEdgeAnchor::TopRight
    )));
    assert!(
        init_cmds.contains(&OverlayCommand::WaylandLayerSetKeyboardInteractivity(
            KeyboardFocusPolicy::None
        ))
    );
    assert!(
        init_cmds.contains(&OverlayCommand::WaylandSetInputRegion(Some(
            ScreenRectPx::new(0, 0, 400, 540)
        )))
    );

    // Click-through lock -> empty wl_region, Alt peek -> temporarily restores region without changing config
    wl.set_click_through(true);
    assert!(wl.effective_click_through());
    assert_eq!(wl.effective_input_region_log(), None);
    assert_eq!(
        wl.take_commands(),
        vec![OverlayCommand::WaylandSetInputRegion(None)]
    );

    wl.set_modifier_peek(true);
    assert!(!wl.effective_click_through());
    assert!(wl.config.click_through);
    assert_eq!(
        wl.take_commands(),
        vec![OverlayCommand::WaylandSetInputRegion(Some(
            ScreenRectPx::new(0, 0, 400, 540)
        ))]
    );

    wl.set_modifier_peek(false);
    assert!(wl.effective_click_through());
    assert_eq!(
        wl.take_commands(),
        vec![OverlayCommand::WaylandSetInputRegion(None)]
    );

    // Focus transitions for text inputs
    wl.set_input_focus(OverlayMode::TextInputActive);
    assert_eq!(
        wl.take_commands(),
        vec![OverlayCommand::WaylandLayerSetKeyboardInteractivity(
            KeyboardFocusPolicy::OnDemand
        )]
    );
    wl.set_input_focus(OverlayMode::NonActivating);
    assert_eq!(
        wl.take_commands(),
        vec![OverlayCommand::WaylandLayerSetKeyboardInteractivity(
            KeyboardFocusPolicy::None
        )]
    );

    // 3-state dock sizing
    wl.set_dock_state(DockState::MiniHud, DockEdge::Left, 400, 540);
    assert_eq!(wl.effective_logical_size(), MINI_HUD_SIZE_LOG);
    assert_eq!(wl.effective_physical_size(), (540, 144));
    wl.set_dock_state(DockState::CollapsedPill, DockEdge::Left, 400, 540);
    assert_eq!(wl.effective_logical_size(), COLLAPSED_PILL_SIZE_LOG);
    assert_eq!(wl.effective_physical_size(), (42, 144));

    // GNOME Mutter xdg_toplevel fallback
    let mut gnome = OverlayWindowState::new(SessionType::WaylandXdg, OverlayConfig::default());
    let gnome_cmds = gnome.take_commands();
    assert!(gnome_cmds.contains(&OverlayCommand::WaylandXdgSetAppId(APP_ID.to_string())));
    assert_eq!(gnome.self_screen_rect_px(), None);

    // X11 & Win32 build-gated state checks
    let mut x11 = OverlayWindowState::new(SessionType::X11, OverlayConfig::default());
    let x11_cmds = x11.take_commands();
    assert!(x11_cmds.contains(&OverlayCommand::X11SetNetWmStateAbove(true)));
    assert!(x11_cmds.contains(&OverlayCommand::X11SetWmHintsInput(false)));
    assert!(x11.self_screen_rect_px().is_some());

    let mut win_old = OverlayWindowState::new(SessionType::Win32, OverlayConfig::default())
        .with_windows_build(18363);
    assert!(win_old.take_commands().contains(
        &OverlayCommand::Win32SetDisplayAffinityExcludeFromCapture(false)
    ));

    let mut win_new = OverlayWindowState::new(SessionType::Win32, OverlayConfig::default())
        .with_windows_build(19041);
    assert!(win_new.take_commands().contains(
        &OverlayCommand::Win32SetDisplayAffinityExcludeFromCapture(true)
    ));
}

#[cfg(target_os = "linux")]
#[test]
fn x11_lock_mask_permutations_cover_numlock_and_capslock() {
    use lexigame_os::x11_backend::{normalize_x11_mod_mask, x11_lock_mask_permutations};
    use x11rb::protocol::xproto::ModMask;

    let base = ModMask::CONTROL | ModMask::SHIFT;
    let perms = x11_lock_mask_permutations(base);
    assert_eq!(perms[0], base);
    assert_eq!(perms[1], base | ModMask::LOCK);
    assert_eq!(perms[2], base | ModMask::M2);
    assert_eq!(perms[3], base | ModMask::LOCK | ModMask::M2);

    for p in perms {
        assert_eq!(normalize_x11_mod_mask(u16::from(p)), u16::from(base));
    }
}

#[test]
fn roi_self_masking_and_pixel_conversions() {
    // 10x10 white BGRA8 frame at (100, 100)
    let mut frame = CaptureFrame {
        frame_id: 1,
        timestamp_ms: 42,
        source_mode: SourceMode::SubtitleWatch,
        monitor_id: "DP-1".into(),
        dpi_scale: 1.5,
        screen_rect_px: ScreenRectPx::new(100, 100, 10, 10),
        width: 10,
        height: 10,
        bgra_bytes: vec![255; 10 * 10 * 4],
    };

    // Non-overlapping overlay leaves frame untouched
    assert_eq!(
        apply_self_exclusion_mask(&mut frame, Some(ScreenRectPx::new(0, 0, 50, 50))),
        None
    );
    assert_eq!(&frame.bgra_bytes[0..4], &[255, 255, 255, 255]);

    // Partial overlap [105..115, 106..112] -> local x in [5..10), y in [6..10)
    let masked = apply_self_exclusion_mask(&mut frame, Some(ScreenRectPx::new(105, 106, 10, 6)));
    assert_eq!(masked, Some(ScreenRectPx::new(105, 106, 5, 4)));

    // Pixel (0, 0) outside overlap remains white; pixel (6, 7) inside overlap becomes opaque black
    let outside_off = 0;
    assert_eq!(
        &frame.bgra_bytes[outside_off..outside_off + 4],
        &[255, 255, 255, 255]
    );
    let inside_off = (7 * 10 + 6) * 4;
    assert_eq!(
        &frame.bgra_bytes[inside_off..inside_off + 4],
        &[0, 0, 0, 255]
    );

    assert_eq!(
        rect_intersection(
            ScreenRectPx::new(0, 0, 10, 10),
            ScreenRectPx::new(10, 0, 5, 5)
        ),
        None
    );

    // Normalized ROI crop check
    let mut src = vec![0u8; 4 * 4 * 4];
    let target_px = (2 * 4 + 1) * 4;
    src[target_px..target_px + 4].copy_from_slice(&[10, 20, 30, 255]);
    let (crop_rect, cropped) =
        crop_bgra8(4, 4, &src, Some(NormalizedRect::new(0.25, 0.5, 0.25, 0.25))).unwrap();
    assert_eq!(crop_rect, ScreenRectPx::new(1, 2, 1, 1));
    assert_eq!(cropped, vec![10, 20, 30, 255]);

    // HDR FP16 scRGB tone-mapping (1.0 and 4.0 linear -> bright SDR without overflow/clipping)
    let fp16_one = 0x3c00_u16.to_le_bytes();
    let fp16_hdr = 0x4400_u16.to_le_bytes(); // 4.0 linear
    let mut hdr_row = Vec::new();
    hdr_row.extend_from_slice(&fp16_hdr); // R = 4.0
    hdr_row.extend_from_slice(&fp16_one); // G = 1.0
    hdr_row.extend_from_slice(&0x0000_u16.to_le_bytes()); // B = 0.0
    hdr_row.extend_from_slice(&fp16_one); // A = 1.0
    let sdr = hdr_fp16_scrgb_to_bgra8(1, 1, 8, &hdr_row).unwrap();
    assert_eq!(sdr[0], 0); // B
    assert!(sdr[1] > 180 && sdr[1] < 240); // G tone-mapped
    assert!(sdr[2] > sdr[1]); // R (4.0) > G (1.0) after Reinhard tone-map
    assert_eq!(sdr[3], 255); // A

    // 10-bit R10G10B10A2 -> BGRA8
    let packed: u32 = 1023 | (512 << 10) | (256 << 20) | (3 << 30);
    let ten_bit = r10g10b10a2_to_bgra8(1, 1, 4, &packed.to_le_bytes()).unwrap();
    assert_eq!(ten_bit, vec![64, 128, 255, 255]);

    // Premultiplied ARGB8888 & softbuffer 0x00RRGGBB
    let rgba = [200u8, 100, 50, 128];
    let mut argb = [0u8; 4];
    rgba8_to_premultiplied_argb8888(&rgba, &mut argb);
    assert_eq!(argb[3], 128);
    assert!(argb[2] <= 101 && argb[2] >= 99); // ~100 premultiplied R
    let mut sb = [0u32; 1];
    rgba8_to_softbuffer_u32(&rgba, &mut sb);
    assert_eq!(sb[0], 0x00c86432);
}

#[tokio::test]
async fn pipewire_binary_framing_and_shm_ring_roundtrip() {
    let f1_bytes = vec![11u8, 22, 33, 255, 44, 55, 66, 255]; // 2x1
    let f2_bytes = vec![99u8; 3 * 2 * 4]; // 3x2

    let mut wire = encode_bridge_frame(2, 1, 1001, &f1_bytes).unwrap();
    wire.extend_from_slice(&encode_bridge_frame(3, 2, 1034, &f2_bytes).unwrap());

    // Sync reader
    let mut cur = Cursor::new(&wire);
    let r1 = read_bridge_frame_sync(&mut cur).unwrap().unwrap();
    let r2 = read_bridge_frame_sync(&mut cur).unwrap().unwrap();
    assert!(read_bridge_frame_sync(&mut cur).unwrap().is_none());
    assert_eq!(
        r1,
        PipeWireFrame {
            width: 2,
            height: 1,
            timestamp_ms: 1001,
            bgra_bytes: f1_bytes.clone(),
        }
    );
    assert_eq!(r2.width, 3);
    assert_eq!(r2.height, 2);
    assert_eq!(r2.timestamp_ms, 1034);
    assert_eq!(r2.bgra_bytes, f2_bytes);

    // Async reader
    let mut acur = Cursor::new(&wire);
    let ar1 = read_bridge_frame_async(&mut acur).await.unwrap().unwrap();
    let ar2 = read_bridge_frame_async(&mut acur).await.unwrap().unwrap();
    assert!(read_bridge_frame_async(&mut acur).await.unwrap().is_none());
    assert_eq!(ar1, r1);
    assert_eq!(ar2, r2);

    // Truncated payload & invalid dimensions fail cleanly
    let mut truncated = Cursor::new(&wire[..20]);
    assert!(read_bridge_frame_sync(&mut truncated).is_err());
    assert!(encode_bridge_frame(0, 10, 0, &[]).is_err());

    // SHM ring binary layout (`LXGMSHM1`) decoding
    let slot_stride = 4096usize;
    let total_len = SHM_FILE_HEADER_LEN + 2 * slot_stride;
    let mut ring = vec![0u8; total_len];
    ring[0..8].copy_from_slice(SHM_RING_MAGIC);
    ring[8..12].copy_from_slice(&SHM_RING_VERSION.to_le_bytes());
    ring[12..16].copy_from_slice(&2u32.to_le_bytes());
    ring[16..20].copy_from_slice(&(slot_stride as u32).to_le_bytes());
    ring[20..24].copy_from_slice(&1u32.to_le_bytes()); // latest_slot = 1
    ring[24..32].copy_from_slice(&2u64.to_le_bytes()); // write_seq = 2

    let slot_off = SHM_FILE_HEADER_LEN + slot_stride;
    ring[slot_off..slot_off + 8].copy_from_slice(&2u64.to_le_bytes());
    ring[slot_off + 8..slot_off + 16].copy_from_slice(&5555u64.to_le_bytes());
    ring[slot_off + 16..slot_off + 20].copy_from_slice(&2u32.to_le_bytes());
    ring[slot_off + 20..slot_off + 24].copy_from_slice(&1u32.to_le_bytes());
    ring[slot_off + 24..slot_off + 28].copy_from_slice(&8u32.to_le_bytes());
    ring[slot_off + SHM_SLOT_HEADER_LEN..slot_off + SHM_SLOT_HEADER_LEN + 8]
        .copy_from_slice(&f1_bytes);

    let (seq, shm_frame) = decode_shm_ring_latest(&ring).unwrap().unwrap();
    assert_eq!(seq, 2);
    assert_eq!(shm_frame.timestamp_ms, 5555);
    assert_eq!(shm_frame.bgra_bytes, f1_bytes);
}

#[cfg(unix)]
#[tokio::test]
async fn uds_lexigame_ctl_server_client_roundtrip() {
    use lexigame_os::ipc::unix_uds::{send_uds_action, send_uds_command, UdsCtlServer};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let sock_path = std::env::temp_dir().join(format!(
        "lexigame-os-ctl-test-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));

    let mut server = UdsCtlServer::bind(&sock_path).expect("bind UDS ctl server");
    server.set_status_provider(Arc::new(|| "watching:elden-ring".to_string()));

    let all_actions = [
        HotkeyAction::Snip,
        HotkeyAction::CursorLookup,
        HotkeyAction::ToggleWatch,
        HotkeyAction::ToggleClickThrough,
        HotkeyAction::ToggleDock,
        HotkeyAction::AnalyzeSentence,
        HotkeyAction::SaveCard,
        HotkeyAction::RevealHint,
    ];

    for action in all_actions {
        let ack = send_uds_action(&sock_path, action)
            .await
            .expect("send_uds_action");
        assert!(ack.ok);
        assert_eq!(ack.command, Some(CtlCommand::from(action)));
        assert_eq!(ack.action, Some(action));
        let received = tokio::time::timeout(Duration::from_secs(2), server.recv())
            .await
            .expect("timeout waiting for UDS action")
            .expect("UDS channel closed");
        assert_eq!(received, action);
    }

    // Extended CtlCommand variants (Review, Ping, Status, Quit) + recv_command()
    for (cmd, expected_status) in [
        (CtlCommand::Review, Some("accepted")),
        (CtlCommand::Ping, Some("pong")),
        (CtlCommand::Status, Some("watching:elden-ring")),
        (CtlCommand::Quit, Some("accepted")),
    ] {
        let ack = send_uds_command(&sock_path, cmd)
            .await
            .expect("send_uds_command");
        assert!(ack.ok);
        assert_eq!(ack.command, Some(cmd));
        assert_eq!(ack.action, None);
        assert_eq!(ack.status.as_deref(), expected_status);

        let received = tokio::time::timeout(Duration::from_secs(2), server.recv_command())
            .await
            .expect("timeout waiting for UDS command")
            .expect("UDS channel closed");
        assert_eq!(received, cmd);
    }

    // Envelope JSON formats & backwards compatibility
    assert_eq!(
        decode_ctl_action(br#"{"action":"cursor_lookup"}"#).unwrap(),
        HotkeyAction::CursorLookup
    );
    assert_eq!(
        decode_ctl_command(br#"{"command":"review"}"#).unwrap(),
        CtlCommand::Review
    );
    assert!(decode_ctl_action(br#"{"command":"ping"}"#).is_err());
    assert!(encode_ctl_action(HotkeyAction::Snip)
        .unwrap()
        .ends_with(b"\n"));
    assert!(encode_ctl_command(CtlCommand::Quit)
        .unwrap()
        .ends_with(b"\n"));

    let mut raw_client = UnixStream::connect(&sock_path).await.unwrap();
    raw_client.write_all(b"not-valid-json\n").await.unwrap();
    raw_client.flush().await.unwrap();
    let mut line = String::new();
    BufReader::new(raw_client)
        .read_line(&mut line)
        .await
        .unwrap();
    assert!(line.contains("\"ok\":false"));
}

#[tokio::test]
async fn linux_cli_audio_sink_probing_and_headless_adapters() {
    // Priority order: pw-play -> paplay -> aplay -> gst-launch-1.0
    let p1 = MockProbe::from_names(&["aplay", "paplay", "pw-play", "gst-launch-1.0"]);
    assert_eq!(probe_first_cli_player_with(&p1).as_deref(), Some("pw-play"));

    let p2 = MockProbe::from_names(&["aplay", "paplay", "gst-launch-1.0"]);
    assert_eq!(probe_first_cli_player_with(&p2).as_deref(), Some("paplay"));

    let p3 = MockProbe::from_names(&["gst-launch-1.0"]);
    assert_eq!(
        probe_first_cli_player_with(&p3).as_deref(),
        Some("gst-launch-1.0")
    );

    let empty = MockProbe::from_names(&[]);
    assert_eq!(probe_first_cli_player_with(&empty), None);
    let empty_sink = LinuxCliAudioSink::detect_with(&empty);
    assert_eq!(empty_sink.backend_name(), "linux_cli_none");
    assert!(empty_sink
        .play_file(Path::new("/nonexistent.wav"), 1.0, 1.0)
        .await
        .is_err());

    // TTS fallback probing: espeak-ng -> spd-say
    let tts_probe = MockProbe::from_names(&["spd-say", "espeak-ng"]);
    assert_eq!(
        probe_first_cli_tts_with(&tts_probe).as_deref(),
        Some("espeak-ng")
    );
    let tts_sink = LinuxCliAudioSink::detect_with(&tts_probe);
    assert_eq!(tts_sink.detected_tts_fallback(), Some("espeak-ng"));

    // Argument builders
    let pw_args = CliPlayerKind::PwPlay.build_args(Path::new("/tmp/a.wav"), 0.85, 1.25);
    assert_eq!(
        pw_args,
        vec!["--volume", "0.85", "--rate", "60000", "/tmp/a.wav"]
    );
    let pa_args = CliPlayerKind::Paplay.build_args(Path::new("/tmp/a.wav"), 0.5, 1.0);
    assert_eq!(pa_args, vec!["--volume=32768", "/tmp/a.wav"]);
    let gst_args = CliPlayerKind::GstLaunch.build_args(Path::new("/tmp/a.wav"), 1.0, 1.0);
    assert!(gst_args.contains(&"uri=file:///tmp/a.wav".to_string()));
    assert_eq!(
        build_cli_tts_args("espeak-ng", "vanquish", 1.0).unwrap(),
        vec!["-s", "175", "vanquish"]
    );
    assert_eq!(
        build_cli_tts_args("spd-say", "omen", 1.5).unwrap(),
        vec!["-r", "50", "omen"]
    );

    // Headless overlay & capture validation
    let mut h_overlay = HeadlessOverlay::new(stub_capabilities(), OverlayConfig::default());
    assert!(h_overlay.present_rgba(2, 2, &[0u8; 4]).is_err()); // length mismatch
    h_overlay.present_rgba(2, 2, &[0u8; 16]).unwrap();
    assert_eq!(h_overlay.last_frame_size(), Some((2, 2)));
    h_overlay.push_test_event(OverlayInputEvent::TextInput("eldritch".into()));
    h_overlay.push_test_event(OverlayInputEvent::Key {
        code: "Enter".into(),
        pressed: true,
        repeat: false,
        ctrl: false,
        shift: false,
        alt: false,
    });
    let drained = h_overlay.poll_events().unwrap();
    assert_eq!(drained.len(), 2);
    assert!(h_overlay.poll_events().unwrap().is_empty());

    // Cross-platform button / key / text input mappings
    assert_eq!(wayland_button_to_index(272), 0);
    assert_eq!(wayland_button_to_index(273), 1);
    assert_eq!(wayland_button_to_index(274), 2);
    assert_eq!(x11_button_to_index(1), 0);
    assert_eq!(x11_button_to_index(3), 1);
    assert_eq!(x11_button_to_index(2), 2);
    assert_eq!(filter_text_input("\r\x08"), None);
    assert_eq!(filter_text_input("slain\n").as_deref(), Some("slain"));
    assert_eq!(
        keysym_to_code_and_text(0xff0d, false, false),
        (Some("Enter".into()), None)
    );
    assert_eq!(
        keysym_to_code_and_text(0x0061, false, false),
        (Some("A".into()), Some("a".into()))
    );
    assert_eq!(
        keysym_to_code_and_text(0x0061, true, false),
        (Some("A".into()), None)
    );
    assert_eq!(win32_vk_to_code(0x0D).as_deref(), Some("Enter"));
    assert_eq!(win32_vk_to_code(0x70).as_deref(), Some("F1"));

    let mut h_cap = HeadlessCaptureBackend::new();
    h_cap.start(SourceMode::ScreenSnip, None).await.unwrap();
    assert!(h_cap.grab_frame(None).await.is_err());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn pipewire_bridge_spawns_videotestsrc_and_decodes_cropped_bgra8() {
    use lexigame_os::pipewire_bridge::linux_spawn::PipeWireBridgeProcess;
    use lexigame_os::pipewire_bridge::resolve_bridge_script_path;

    assert!(resolve_bridge_script_path().is_ok());

    let bridge = PipeWireBridgeProcess::spawn_videotestsrc(160, 120, 3, Some((16, 12, 80, 40)))
        .expect("spawn pw_screencast_bridge.py --source videotestsrc");
    let frame = bridge
        .latest_or_wait(Duration::from_secs(5))
        .await
        .expect("receive decoded BGRA8 frame from pw_screencast_bridge");
    assert_eq!(frame.width, 80);
    assert_eq!(frame.height, 40);
    assert_eq!(frame.bgra_bytes.len(), 80 * 40 * 4);
    // Opaque SMPTE test bars have alpha == 255
    assert_eq!(frame.bgra_bytes[3], 255);
    bridge.stop().await.expect("stop bridge cleanly");
}

#[cfg(unix)]
#[tokio::test]
async fn linux_cli_audio_sink_executes_mock_player_and_cleans_temp_wav() {
    use std::os::unix::fs::PermissionsExt;

    let tmp_dir = std::env::temp_dir().join(format!("lexigame-audio-test-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let script_path = tmp_dir.join("mock-pw-play");
    let log_path = tmp_dir.join("invoked.txt");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n",
        log_path.display()
    );
    std::fs::write(&script_path, script).unwrap();
    let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script_path, perms).unwrap();

    struct SingleProbe(PathBuf);
    impl BinaryProbe for SingleProbe {
        fn find_binary(&self, name: &str) -> Option<PathBuf> {
            (name == "pw-play").then(|| self.0.clone())
        }
    }

    let sink = LinuxCliAudioSink::detect_with(&SingleProbe(script_path.clone()));
    assert_eq!(sink.backend_name(), "pw-play");

    let wav_stub = b"RIFF\x24\x00\x00\x00WAVEfmt ";
    sink.play_pcm_wav(wav_stub, 0.75).await.unwrap();
    let logged = std::fs::read_to_string(&log_path).unwrap();
    assert!(logged.contains("--volume"));
    assert!(logged.contains("0.75"));
    // Verify the temporary WAV file was removed after playback finished
    let wav_arg = logged.lines().last().unwrap();
    assert!(!Path::new(wav_arg).exists());

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
