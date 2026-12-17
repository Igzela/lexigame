use std::collections::BTreeSet;
use std::sync::Arc;

use ab_glyph::{Font as _, FontRef, GlyphId};
use egui::{FontData, FontDefinitions, FontFamily};
use fontdb::{Database, FaceInfo, ID};

const LATIN_IPA_PROBES: &[char] = &['A', 'z', 'ə', 'ɔ', 'ˈ', 'ɪ', 'ʃ'];
const CJK_PROBES: &[char] = &['句', '式', '拆', '解', '学'];

const LATIN_IPA_FAMILIES: &[&str] = &[
    "Noto Sans",
    "DejaVu Sans",
    "Segoe UI",
    "Liberation Sans",
    "Ubuntu",
    "Cantarell",
    "Arial",
    "Carlito",
];

const CJK_FAMILIES: &[&str] = &[
    "Noto Sans CJK SC",
    "Noto Sans CJK TC",
    "Noto Sans CJK JP",
    "Noto Sans CJK HK",
    "Source Han Sans SC",
    "Microsoft YaHei",
    "Microsoft YaHei UI",
    "PingFang SC",
    "WenQuanYi Micro Hei",
    "Droid Sans Fallback",
    "SimHei",
    "Noto Serif CJK SC",
];

const MONO_FAMILIES: &[&str] = &[
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Consolas",
    "Cascadia Mono",
    "Adwaita Mono",
    "JetBrains Mono",
];

/// Summary of system fonts discovered via `fontdb` and verified via `ab_glyph`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FontDiscoveryReport {
    pub latin_ipa_font: Option<String>,
    pub cjk_font: Option<String>,
    pub mono_font: Option<String>,
    pub loaded_faces: Vec<String>,
    pub used_builtin_fallback: bool,
    pub ipa_glyphs_verified: bool,
    pub cjk_glyphs_verified: bool,
}

#[derive(Clone)]
struct LoadedFontFace {
    key: String,
    family_name: String,
    bytes: Arc<Vec<u8>>,
    face_index: u32,
    covers_ipa: bool,
    covers_cjk: bool,
}

/// Pure-Rust cross-platform font loader backed by `fontdb` + `ab_glyph`.
pub struct FontLoader;

impl FontLoader {
    /// Scans OS system fonts (Linux & Windows paths via `fontdb`) and builds `egui::FontDefinitions`
    /// covering Latin, IPA, and CJK with fallback to `egui`'s built-in fonts.
    pub fn discover_and_build_definitions() -> (FontDefinitions, FontDiscoveryReport) {
        let mut db = Database::new();
        db.load_system_fonts();
        Self::from_fontdb(&db)
    }

    /// Builds `egui::FontDefinitions` from an existing `fontdb::Database`.
    pub fn from_fontdb(db: &Database) -> (FontDefinitions, FontDiscoveryReport) {
        let mut defs = FontDefinitions::default();
        let mut report = FontDiscoveryReport::default();

        let latin_face = find_best_face(db, LATIN_IPA_FAMILIES, LATIN_IPA_PROBES, true);
        let cjk_face = find_best_face(db, CJK_FAMILIES, CJK_PROBES, false);
        let mono_face = find_best_face(db, MONO_FAMILIES, &['A', '0', '_', '-'], false);

        let mut proportional_front: Vec<String> = Vec::new();
        let mut mono_front: Vec<String> = Vec::new();

        if let Some(face) = latin_face {
            report.latin_ipa_font = Some(face.family_name.clone());
            report.ipa_glyphs_verified = face.covers_ipa;
            report.loaded_faces.push(face.family_name.clone());
            proportional_front.push(face.key.clone());
            insert_font_data(&mut defs, face);
        }

        if let Some(face) = cjk_face {
            report.cjk_font = Some(face.family_name.clone());
            report.cjk_glyphs_verified = face.covers_cjk;
            report.loaded_faces.push(face.family_name.clone());
            proportional_front.push(face.key.clone());
            mono_front.push(face.key.clone());
            insert_font_data(&mut defs, face);
        }

        if let Some(face) = mono_face {
            report.mono_font = Some(face.family_name.clone());
            report.loaded_faces.push(face.family_name.clone());
            // Keep monospace primary ahead of CJK fallback inside Monospace family
            mono_front.insert(0, face.key.clone());
            insert_font_data(&mut defs, face);
        }

        if proportional_front.is_empty() && mono_front.is_empty() {
            report.used_builtin_fallback = true;
            return (defs, report);
        }

        // Preserve egui's built-in fonts (`Ubuntu-Light`, `Hack`, `egui-icons`) as fallback tail.
        if !proportional_front.is_empty() {
            if let Some(list) = defs.families.get_mut(&FontFamily::Proportional) {
                let tail = list.clone();
                let mut merged = proportional_front;
                for name in tail {
                    if !merged.contains(&name) {
                        merged.push(name);
                    }
                }
                *list = merged;
            }
        }

        if !mono_front.is_empty() {
            if let Some(list) = defs.families.get_mut(&FontFamily::Monospace) {
                let tail = list.clone();
                let mut merged = mono_front;
                for name in tail {
                    if !merged.contains(&name) {
                        merged.push(name);
                    }
                }
                *list = merged;
            }
        }

        (defs, report)
    }

    /// Inspects raw font bytes at `face_index` with `ab_glyph` for presence of all probe glyphs.
    pub fn covers_chars(bytes: &[u8], face_index: u32, probes: &[char]) -> bool {
        let Ok(font) = FontRef::try_from_slice_and_index(bytes, face_index) else {
            return false;
        };
        probes.iter().all(|&ch| font.glyph_id(ch) != GlyphId(0))
    }
}

fn insert_font_data(defs: &mut FontDefinitions, face: LoadedFontFace) {
    let font_data = FontData {
        font: face.bytes,
        index: face.face_index,
        tweak: Default::default(),
    };
    defs.font_data.insert(face.key, Arc::new(font_data));
}

fn find_best_face(
    db: &Database,
    preferred_families: &[&str],
    probes: &[char],
    require_regular_style: bool,
) -> Option<LoadedFontFace> {
    let mut candidate_ids: Vec<(String, ID)> = Vec::new();
    let mut seen_ids = BTreeSet::new();

    for &family_name in preferred_families {
        let query = fontdb::Query {
            families: &[fontdb::Family::Name(family_name)],
            weight: fontdb::Weight::NORMAL,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        if let Some(id) = db.query(&query) {
            if seen_ids.insert(id) {
                candidate_ids.push((family_name.to_string(), id));
            }
        }
    }

    // Also scan all faces matching any preferred family name substring (handles localized/condensed names)
    for face in db.faces() {
        if require_regular_style
            && (face.style != fontdb::Style::Normal || face.weight != fontdb::Weight::NORMAL)
        {
            continue;
        }
        for (fam, _) in &face.families {
            if preferred_families
                .iter()
                .any(|pref| fam.eq_ignore_ascii_case(pref))
                && seen_ids.insert(face.id)
            {
                candidate_ids.push((fam.clone(), face.id));
            }
        }
    }

    // Fallback: scan remaining faces in db to see if any face passes the glyph probe check.
    for face in db.faces() {
        if face.style != fontdb::Style::Normal {
            continue;
        }
        if seen_ids.insert(face.id) {
            let fam = face_primary_family(face);
            candidate_ids.push((fam, face.id));
        }
    }

    // First pass: prefer faces where `ab_glyph` explicitly verifies every probe glyph.
    for (fam, id) in &candidate_ids {
        if let Some(loaded) = try_load_face(db, *id, fam, probes, true) {
            return Some(loaded);
        }
    }

    // Second pass: allow preferred-family variable/CFF2 fonts that `ab_glyph` cannot outline-parse
    // directly (`skrifa` inside `egui` 0.38 supports CFF2 variable TTCs like NotoSansCJK-VF.ttc).
    for (fam, id) in &candidate_ids {
        if preferred_families
            .iter()
            .any(|pref| fam.eq_ignore_ascii_case(pref))
        {
            if let Some(loaded) = try_load_face(db, *id, fam, probes, false) {
                return Some(loaded);
            }
        }
    }

    None
}

fn face_primary_family(face: &FaceInfo) -> String {
    face.families
        .first()
        .map(|(name, _)| name.clone())
        .unwrap_or_else(|| face.post_script_name.clone())
}

fn try_load_face(
    db: &Database,
    id: ID,
    family_name: &str,
    probes: &[char],
    require_ab_glyph_match: bool,
) -> Option<LoadedFontFace> {
    let mut result: Option<LoadedFontFace> = None;

    db.with_face_data(id, |data, face_index| {
        let covers_probes = FontLoader::covers_chars(data, face_index, probes);
        if require_ab_glyph_match && !covers_probes {
            return;
        }

        // Skip tiny/invalid blobs and non-TTF/OTF PostScript Type1 `.t1` files.
        let valid_sfnt = data.len() >= 12
            && matches!(
                &data[0..4],
                b"\x00\x01\x00\x00" | b"OTTO" | b"ttcf" | b"true"
            );
        if !valid_sfnt {
            return;
        }

        let covers_ipa = FontLoader::covers_chars(data, face_index, LATIN_IPA_PROBES);
        let covers_cjk = FontLoader::covers_chars(data, face_index, CJK_PROBES);

        let key = format!("lexigame-{}-{}", sanitize_key(family_name), face_index);
        result = Some(LoadedFontFace {
            key,
            family_name: family_name.to_string(),
            bytes: Arc::new(data.to_vec()),
            face_index,
            covers_ipa,
            covers_cjk,
        });
    });

    result
}

fn sanitize_key(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}
