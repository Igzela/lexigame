use std::path::PathBuf;

use lexigame_types::*;
use uuid::Uuid;

#[test]
fn seam2_source_mode_and_dpi_conversions() {
    let json = serde_json::to_string(&SourceMode::SubtitleWatch).unwrap();
    assert_eq!(json, "\"subtitle_watch\"");
    assert_eq!(
        serde_json::from_str::<SourceMode>("\"screen_snip\"").unwrap(),
        SourceMode::ScreenSnip
    );
    assert_eq!(
        serde_json::from_str::<SourceMode>("\"cursor_snip\"").unwrap(),
        SourceMode::CursorSnip
    );

    // Host 1.5x fractional scaling: 1280x720 logical -> 1920x1080 physical
    assert_eq!(logical_to_physical(100.0, 0.0, 1.5), 150);
    assert_eq!(logical_extent_to_physical(1280.0, 1.5), 1920);
    assert_eq!(logical_extent_to_physical(720.0, 1.5), 1080);

    let norm = NormalizedRect::new(0.1, 0.75, 0.8, 0.2);
    let phys = norm.to_physical(1920, 1080);
    assert_eq!(phys, ScreenRectPx::new(192, 810, 1536, 216));
    let roundtrip = NormalizedRect::from_physical(phys, 1920, 1080);
    assert!((roundtrip.x - 0.1).abs() < 0.01);
    assert!((roundtrip.w - 0.8).abs() < 0.01);

    assert!(ScreenRectPx::new(0, 0, 100, 100).overlaps(&ScreenRectPx::new(50, 50, 20, 20)));
    assert!(!ScreenRectPx::new(0, 0, 100, 100).overlaps(&ScreenRectPx::new(100, 0, 20, 20)));
}

#[test]
fn seam2_capture_frame_black_detection() {
    let black = CaptureFrame {
        frame_id: 1,
        timestamp_ms: 1000,
        source_mode: SourceMode::SubtitleWatch,
        monitor_id: "eDP-1".into(),
        dpi_scale: 1.5,
        screen_rect_px: ScreenRectPx::new(0, 0, 64, 64),
        width: 64,
        height: 64,
        bgra_bytes: vec![0u8; 64 * 64 * 4],
    };
    assert!(black.is_near_black());

    let mut varied_bytes = vec![20u8; 64 * 64 * 4];
    for (i, chunk) in varied_bytes.chunks_exact_mut(4).enumerate() {
        let v = ((i * 17) % 250) as u8;
        chunk[0] = v;
        chunk[1] = v;
        chunk[2] = v;
        chunk[3] = 255;
    }
    let non_black = CaptureFrame {
        bgra_bytes: varied_bytes,
        ..black
    };
    assert!(!non_black.is_near_black());
}

#[test]
fn seam3_ocr_word_offsets_and_unicode_slicing() {
    let sentence_text = "Wait—the knight had slain, yet stood.";
    let char_start = sentence_text
        .find("slain")
        .map(|b| sentence_text[..b].chars().count())
        .unwrap();
    let char_end = char_start + "slain".chars().count();

    let sentence = OcrSentence {
        sentence_id: 0,
        text: sentence_text.to_string(),
        word_range: [0, 6],
    };
    assert_eq!(
        sentence.slice_char_span(char_start, char_end),
        Some("slain")
    );

    let word = OcrWord {
        reading_index: 4,
        line_index: 0,
        sentence_id: 0,
        raw_text: "slain,".into(),
        clean_text: "slain".into(),
        char_start,
        char_end,
        confidence: 0.96,
        bbox_norm: NormalizedRect::new(0.21, 0.18, 0.05, 0.24),
        joined_from_hyphen: false,
    };

    let snap = OcrSnapshot {
        snapshot_id: Uuid::new_v4(),
        frame_id: 42,
        timestamp_ms: 2048,
        source_mode: SourceMode::SubtitleWatch,
        engine: OcrEngineKind::OnnxPpOcrV5,
        latency_ms: 68,
        is_stream_update: true,
        replaces_snapshot_id: None,
        mean_confidence: 0.94,
        low_confidence_flag: false,
        image_dimensions: OcrDimensions { w: 1280, h: 180 },
        crop_artifact_id: Some("media/screenshots/ab/ab12.webp".into()),
        sentences: vec![sentence],
        words: vec![word],
    };

    let req = LookupRequest {
        snapshot_id: snap.snapshot_id,
        selection_mode: SelectionMode::Word,
        enclosing_sentence: snap.sentences[0].text.clone(),
        selected_text: "slain".into(),
        clicked_char_span: [char_start, char_end],
        selected_word_indices: vec![4],
        mean_ocr_confidence: 0.96,
        crop_artifact_id: snap.crop_artifact_id.clone(),
        line_bbox_norm: Some(NormalizedRect::new(0.03, 0.15, 0.92, 0.65)),
        game_profile_id: "elden-ring".into(),
        trigger_vlm_refine: false,
    };

    let roundtrip: LookupRequest =
        serde_json::from_str(&serde_json::to_string(&req).unwrap()).unwrap();
    assert_eq!(roundtrip, req);
}

#[test]
fn seam4_sentence_analysis_roundtrip_and_char_range_realignment() {
    let mut analysis = LexiGameSentenceAnalysis {
        source_text:
            "Should you seek Malenia's Blade, heed my warning and ward off the creeping blight."
                .into(),
        idiomatic_zh: "倘若你要寻觅玛莲妮亚之刃，请听从我的警告，挡住那蔓延的荒疫。".into(),
        literal_mapping: vec![
            LiteralMappingItem {
                en_span: "Should you seek Malenia's Blade,".into(),
                char_range: [999, 999], // intentionally corrupted LLM count
                literal_zh: "倘若你寻找玛莲妮亚之刃，".into(),
                syntactic_role: SyntacticRole::ClauseMarker,
            },
            LiteralMappingItem {
                en_span: "heed my warning".into(),
                char_range: [0, 0],
                literal_zh: "听从我的警告".into(),
                syntactic_role: SyntacticRole::Predicate,
            },
            LiteralMappingItem {
                en_span: "and ward off the creeping blight.".into(),
                char_range: [1, 2],
                literal_zh: "并抵御那正在蔓延的荒疫。".into(),
                syntactic_role: SyntacticRole::Predicate,
            },
        ],
        syntactic_breakdown: SyntacticBreakdown {
            sentence_pattern_zh: "倒装虚拟条件句 + 并列祈使主句".into(),
            main_clause: MainClause {
                span: "heed my warning and ward off the creeping blight".into(),
                subject: "(you)".into(),
                verb_phrase: "heed ... and ward off".into(),
                object_or_complement: Some("my warning / the creeping blight".into()),
            },
            subordinate_clauses: vec![SubordinateClause {
                clause_type: ClauseType::Conditional,
                connector: Some("Should (inverted)".into()),
                span: "Should you seek Malenia's Blade".into(),
                modifies: Some("heed my warning".into()),
                function_zh: "表假设条件的倒装条件从句".into(),
            }],
            tense_aspect_mood: TenseAspectMood {
                tense: "present".into(),
                aspect: "simple".into(),
                voice: GrammaticalVoice::Active,
                mood: GrammaticalMood::Conditional,
                explanation_zh: "正式/古风警告语气，主句用祈使句。".into(),
            },
            special_constructions: vec![SpecialConstruction {
                kind: SpecialConstructionKind::Inversion,
                span: "Should you seek".into(),
                explanation_zh: "省略 if，将情态动词 should 提前构成倒装条件句。".into(),
            }],
        },
        collocations_and_chunks: vec![CollocationChunk {
            chunk: "ward off".into(),
            lemma_form: "ward off".into(),
            category: ChunkCategory::PhrasalVerb,
            meaning_zh: "挡住；击退；避开".into(),
            usage_note_zh: "常接危险、灾厄或攻击".into(),
        }],
        i_plus_1_notes: vec![IPlus1Note {
            target_item: "ward off".into(),
            item_type: IPlus1ItemType::Vocabulary,
            why_here_zh: "高频战斗动词短语".into(),
            register_tag: RegisterTag::LiteraryArchaic,
            cloze_hint_en: Some(
                "Should you seek Malenia's Blade, heed my warning and ____ the creeping blight."
                    .into(),
            ),
        }],
    };

    analysis.realign_char_ranges();
    assert_eq!(analysis.literal_mapping[0].char_range, [0, 32]);
    assert_eq!(analysis.literal_mapping[1].char_range, [33, 48]);
    assert_eq!(analysis.literal_mapping[2].char_range, [49, 82]);

    let encoded = serde_json::to_string(&analysis).unwrap();
    let decoded: LexiGameSentenceAnalysis = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, analysis);
}

#[test]
fn seam4_and_seam5_sla_and_storage_paths() {
    assert_eq!(FSRS5_DEFAULT_WEIGHTS.len(), 19);
    assert_eq!(ReviewRating::from_u8(3), Some(ReviewRating::Good));
    assert_eq!(ReviewRating::from_u8(9), None);
    assert_eq!(CardState::from_u8(2), Some(CardState::Review));

    let profile = UserProfile::default();
    assert_eq!(profile.gameplay_hint_mode, GameplayHintMode::FlowInstant);
    assert_eq!(profile.fsrs_params_version, 5);

    let paths = StoragePaths::from_root("/tmp/lexigame-test-root");
    assert_eq!(
        paths.user_db_path(),
        PathBuf::from("/tmp/lexigame-test-root/lexigame.db")
    );
    let hash = StoragePaths::tts_content_hash("slain", 1.0);
    assert_eq!(hash.len(), 64);
    assert_eq!(
        paths.screenshot_path("abcdef0123"),
        PathBuf::from("/tmp/lexigame-test-root/media/screenshots/ab/abcdef0123.webp")
    );
    assert_eq!(
        paths.audio_path("piper:en_US-lessac", &hash, "opus"),
        PathBuf::from(format!(
            "/tmp/lexigame-test-root/media/audio/piper_en_US-lessac/{hash}.opus"
        ))
    );
}

#[test]
fn seam1_ctl_command_wire_and_ack_contracts() {
    let cmd_from_hk: CtlCommand = HotkeyAction::Snip.into();
    assert_eq!(cmd_from_hk, CtlCommand::Snip);
    assert_eq!(cmd_from_hk.as_hotkey_action(), Some(HotkeyAction::Snip));
    assert_eq!(CtlCommand::Review.as_hotkey_action(), None);
    assert_eq!(CtlCommand::Ping.as_hotkey_action(), None);
    assert_eq!(CtlCommand::Status.as_hotkey_action(), None);
    assert_eq!(CtlCommand::Quit.as_hotkey_action(), None);

    let wire_env: CtlWireMessage = serde_json::from_str(r#"{"action":"toggle_dock"}"#).unwrap();
    assert_eq!(wire_env.into_command(), CtlCommand::ToggleDock);

    let wire_cmd: CtlWireMessage = serde_json::from_str(r#"{"command":"ping"}"#).unwrap();
    assert_eq!(wire_cmd.into_command(), CtlCommand::Ping);

    let wire_bare: CtlWireMessage = serde_json::from_str(r#""review""#).unwrap();
    assert_eq!(wire_bare.into_command(), CtlCommand::Review);

    let ack = CtlAck {
        ok: true,
        command: Some(CtlCommand::Status),
        action: None,
        status: Some("watching".into()),
        error: None,
    };
    let json = serde_json::to_string(&ack).unwrap();
    assert!(!json.contains("action"));
    assert!(!json.contains("error"));
    let decoded: CtlAck = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, ack);
}

struct DummyOverlay(PlatformCapabilities);

impl PlatformOverlay for DummyOverlay {
    fn capabilities(&self) -> &PlatformCapabilities {
        &self.0
    }
    fn set_click_through(&mut self, _locked: bool) -> Result<()> {
        Ok(())
    }
    fn set_input_focus(&mut self, _mode: OverlayMode) -> Result<()> {
        Ok(())
    }
    fn set_dock_state(
        &mut self,
        _state: DockState,
        _edge: DockEdge,
        _width_log: u32,
        _height_log: u32,
    ) -> Result<()> {
        Ok(())
    }
    fn self_screen_rect_px(&self) -> Option<ScreenRectPx> {
        None
    }
    fn present_rgba(&mut self, _width: u32, _height: u32, _rgba_bytes: &[u8]) -> Result<()> {
        Ok(())
    }
}

#[test]
fn seam1_overlay_input_event_and_default_poll() {
    let mut overlay = DummyOverlay(PlatformCapabilities {
        os: "linux".into(),
        session_type: SessionType::Headless,
        supports_noactivate: false,
        supports_click_through: false,
        supports_self_exclusion: false,
        supports_global_hotkeys: false,
        capture_backend: "stub".into(),
        hotkey_backend: "stub".into(),
        audio_backend: "stub".into(),
        uipi_elevated_warning: false,
    });
    assert!(overlay.poll_events().unwrap().is_empty());

    let events = vec![
        OverlayInputEvent::CloseRequested,
        OverlayInputEvent::Configured {
            width_log: 400,
            height_log: 540,
        },
        OverlayInputEvent::DpiChanged { dpi_scale: 1.5 },
        OverlayInputEvent::ModifierPeekChanged(true),
        OverlayInputEvent::PointerMoved {
            x_log: 12.5,
            y_log: 44.0,
        },
        OverlayInputEvent::PointerButton {
            button: 0,
            pressed: true,
            x_log: 12.5,
            y_log: 44.0,
        },
        OverlayInputEvent::PointerScroll {
            horizontal: 0.0,
            vertical: -30.0,
        },
        OverlayInputEvent::TextInput("slay".into()),
        OverlayInputEvent::Key {
            code: "Return".into(),
            pressed: true,
            repeat: false,
            ctrl: false,
            shift: false,
            alt: false,
        },
    ];
    let roundtrip: Vec<OverlayInputEvent> =
        serde_json::from_str(&serde_json::to_string(&events).unwrap()).unwrap();
    assert_eq!(roundtrip, events);
}
