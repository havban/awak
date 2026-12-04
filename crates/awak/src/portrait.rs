//! Crew portraits with natural proportions (candidates to replace the
//! anime-style ones in avatar.rs): the same person in three drawing styles,
//! all shapes, nothing to license. Soft: almond eyes, lids, lips, soft
//! shading. Flat: flat colors, small simple eyes. Story: rounder, warmer,
//! eyes a little larger than life.

use crate::crew::Gender;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Soft,
    Flat,
    Story,
}

const SKIN: [(&str, &str); 6] = [("#f6dccb", "#e2bba5"), ("#efcfb5", "#d9ad8f"), ("#e3b896", "#c99674"), ("#c99572", "#ab7754"), ("#a46f4e", "#875638"), ("#7a4f36", "#5f3a26")];
const HAIR: [(&str, &str); 7] = [("#1f1b1d", "#3a3336"), ("#3b2a22", "#5a4033"), ("#5e3b26", "#80553a"), ("#8a4b2a", "#a8653c"), ("#c79a5b", "#e0bb7f"), ("#9a9aa0", "#c4c4ca"), ("#2c2a36", "#4a4757")];
const EYES: [&str; 5] = ["#4a3324", "#2f5a7a", "#3f6b47", "#6b4a2b", "#555a66"];
const CLOTH: [&str; 8] = ["#3b4a6b", "#2f5d50", "#6b3b4a", "#e8e8ee", "#2b2b33", "#c76b3a", "#4a5fa8", "#7a5aa0"];
const BG: [(&str, &str); 6] = [("#eaf1f8", "#cfdcea"), ("#f3ece4", "#e2d3c3"), ("#e9f3ec", "#cfe3d5"), ("#f1ecf6", "#ddd3ea"), ("#f8f0dc", "#ecdcb4"), ("#e6f2f3", "#c8e2e4")];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[(self.next() % items.len() as u64) as usize]
    }
    fn chance(&mut self, p: f64) -> bool {
        (self.next() % 10_000) as f64 / 10_000.0 < p
    }
}

/// A person's portrait in a style: 256 px square, round.
pub fn svg(name: &str, gender: Gender, look: u32, style: Style) -> String {
    let mut r = Rng(crate::avatar::seed(name, look));
    let (skin, skin_sh) = r.pick(&SKIN);
    let (hair, hair_hi) = r.pick(&HAIR);
    let eye = r.pick(&EYES);
    let cloth = r.pick(&CLOTH);
    let (bg1, bg2) = r.pick(&BG);
    let fem = gender == Gender::Female || (gender == Gender::Nonbinary && r.chance(0.5));
    let cut = if fem { r.pick(&["long", "bob", "bun", "long"]) } else { r.pick(&["short", "side", "short", "crop"]) };
    let glasses = r.chance(0.2);
    let outfit = r.pick(&["shirt", "sweater", "blazer", "tee"]);
    portrait(&Look { skin, skin_sh, hair, hair_hi, eye, cloth, bg1, bg2, fem, cut, glasses, outfit }, style, "")
}

/// The Concierge in a style: a bellhop's cap and a bow tie.
pub fn concierge(style: Style) -> String {
    let l = Look {
        skin: "#efcfb5",
        skin_sh: "#d9ad8f",
        hair: "#3b2a22",
        hair_hi: "#5a4033",
        eye: "#4a3324",
        cloth: "#2b2b3a",
        bg1: "#f8f0dc",
        bg2: "#ecdcb4",
        fem: false,
        cut: "side",
        glasses: false,
        outfit: "blazer",
    };
    let extra = r##"<path d="M128 214 L108 203 L108 225 Z" fill="#b5352d"/><path d="M128 214 L148 203 L148 225 Z" fill="#b5352d"/><circle cx="128" cy="214" r="4.5" fill="#8f2b26"/><g transform="translate(0 14) rotate(-7 128 50)"><path d="M98 42 L158 42 L155 66 L101 66 Z" fill="#c4392f"/><path d="M100 56 L156 56 L155 63 L101 63 Z" fill="#d9b25a"/><ellipse cx="128" cy="42" rx="30" ry="6" fill="#d8493e"/><path d="M99 66 L157 66" stroke="#8f2b26" stroke-width="3" stroke-linecap="round"/><circle cx="128" cy="37" r="4" fill="#d9b25a"/></g>"##;
    portrait(&l, style, extra)
}

struct Look {
    skin: &'static str,
    skin_sh: &'static str,
    hair: &'static str,
    hair_hi: &'static str,
    eye: &'static str,
    cloth: &'static str,
    bg1: &'static str,
    bg2: &'static str,
    fem: bool,
    cut: &'static str,
    glasses: bool,
    outfit: &'static str,
}

fn portrait(l: &Look, style: Style, extra: &str) -> String {
    let Look { skin, skin_sh, hair, hair_hi, eye, cloth, bg1, bg2, fem, cut, glasses, outfit } = *l;
    let flat = style == Style::Flat;
    let story = style == Style::Story;
    let mut o = String::with_capacity(5000);
    let mut a = |s: &str| o.push_str(s);
    // Close on the face: the round crop is the view box's circle.
    a(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="40 40 176 176">"#);
    a(&format!(
        r##"<defs><clipPath id="c"><circle cx="128" cy="128" r="88"/></clipPath><radialGradient id="bg" cx="50%" cy="35%" r="75%"><stop offset="0" stop-color="{bg1}"/><stop offset="1" stop-color="{bg2}"/></radialGradient><radialGradient id="face" cx="42%" cy="38%" r="70%"><stop offset="0" stop-color="{skin}"/><stop offset="1" stop-color="{skin_sh}"/></radialGradient><linearGradient id="hair" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{hair_hi}"/><stop offset=".45" stop-color="{hair}"/></linearGradient></defs>"##
    ));
    a(r#"<g clip-path="url(#c)"><rect x="0" y="0" width="256" height="256" fill="url(#bg)"/>"#);
    let hairfill = if flat { format!(r#"fill="{hair}""#) } else { r#"fill="url(#hair)""#.to_string() };
    let facefill = if flat { format!(r#"fill="{skin}""#) } else { r#"fill="url(#face)""#.to_string() };
    // Hair behind the head.
    match cut {
        "long" => a(&format!(r#"<path d="M70 120 C64 66 96 42 128 42 C160 42 192 66 186 120 L192 226 C170 236 86 236 64 226 Z" {hairfill}/>"#)),
        "bob" => a(&format!(r#"<path d="M72 122 C66 70 98 44 128 44 C158 44 190 70 184 122 L186 172 C166 180 90 180 70 172 Z" {hairfill}/>"#)),
        "bun" => a(&format!(r#"<circle cx="128" cy="44" r="20" {hairfill}/>"#)),
        _ => {}
    }
    // Shoulders, outfit, neck.
    a(&format!(r#"<path d="M44 256 C48 216 82 198 128 198 C174 198 208 216 212 256 Z" fill="{cloth}"/>"#));
    match outfit {
        "blazer" => a(r##"<path d="M110 200 L128 234 L146 200 Z" fill="#f2f2f6"/><path d="M88 206 L112 200 L124 256 L98 256 Z M168 206 L144 200 L132 256 L158 256 Z" fill="#000" opacity=".14"/>"##),
        "shirt" => a(r##"<path d="M106 198 L128 220 L150 198 L144 214 L128 228 L112 214 Z" fill="#f2f2f6"/>"##),
        "sweater" => a(r##"<path d="M104 198 C112 210 144 210 152 198" stroke="#000" stroke-opacity=".15" stroke-width="5" fill="none"/>"##),
        _ => a(r##"<path d="M108 199 C116 208 140 208 148 199" stroke="#000" stroke-opacity=".12" stroke-width="3" fill="none"/>"##),
    }
    a(&format!(r#"<path d="M114 168 L142 168 L144 204 C136 210 120 210 112 204 Z" fill="{skin}"/><path d="M114 174 C122 184 134 184 142 174 L142 184 C134 192 122 192 114 184 Z" fill="{skin_sh}" opacity=".7"/>"#));
    // Ears and head: oval, a gentle jaw (rounder for Story).
    let (rx, chin) = if story { (54.0, 186.0) } else { (50.0, 190.0) };
    a(&format!(r#"<ellipse cx="{}" cy="132" rx="7" ry="11" fill="{skin}"/><ellipse cx="{}" cy="132" rx="7" ry="11" fill="{skin}"/>"#, 128.0 - rx, 128.0 + rx));
    a(&format!(
        r#"<path d="M{x0} 118 C{x0} 68 {x1} 68 {x1} 118 C{x1} 150 {x2} {cy} 128 {chin} C{x3} {cy} {x0} 150 {x0} 118 Z" {facefill}/>"#,
        x0 = 128.0 - rx,
        x1 = 128.0 + rx,
        x2 = 128.0 + rx * 0.62,
        x3 = 128.0 - rx * 0.62,
        cy = chin - 14.0,
        chin = chin
    ));
    // Eyes: (white, iris, pupil, highlight, lid), by style.
    let ey = 124.0;
    for (x, side) in [(108.0f64, -1.0f64), (148.0, 1.0)] {
        match style {
            Style::Soft => {
                a(&format!(r##"<path d="M{} {ey} Q{x} {} {} {ey} Q{x} {} {} {ey} Z" fill="#fbfbfb"/>"##, x - 11.0, ey - 7.0, x + 11.0, ey + 5.0, x - 11.0));
                a(&format!(r##"<circle cx="{x}" cy="{}" r="5.6" fill="{eye}"/><circle cx="{x}" cy="{}" r="2.6" fill="#141414"/><circle cx="{}" cy="{}" r="1.4" fill="#fff"/>"##, ey - 0.5, ey - 0.5, x + 1.8, ey - 2.4));
                a(&format!(r##"<path d="M{} {} Q{x} {} {} {}" stroke="#3a2a24" stroke-width="2.2" fill="none" stroke-linecap="round"/>"##, x - 11.5, ey + 0.5, ey - 8.0, x + 11.5, ey - 0.5));
                a(&format!(r##"<path d="M{} {} Q{x} {} {} {}" stroke="#000" stroke-opacity=".12" stroke-width="1.2" fill="none"/>"##, x - 9.0, ey + 3.5, ey + 7.0, x + 9.0, ey + 3.0));
            }
            Style::Flat => {
                a(&format!(r##"<ellipse cx="{x}" cy="{ey}" rx="4.2" ry="5" fill="#2a211d"/><circle cx="{}" cy="{}" r="1.4" fill="#fff"/>"##, x + 1.3, ey - 1.6));
            }
            Style::Story => {
                a(&format!(r##"<ellipse cx="{x}" cy="{ey}" rx="9" ry="9.5" fill="#fbfbfb"/><circle cx="{x}" cy="{}" r="6.2" fill="{eye}"/><circle cx="{x}" cy="{}" r="3" fill="#141414"/><circle cx="{}" cy="{}" r="2" fill="#fff"/><circle cx="{}" cy="{}" r="1" fill="#fff"/>"##, ey + 0.5, ey + 0.5, x + 2.2, ey - 2.2, x - 2.0, ey + 2.6));
                a(&format!(r##"<path d="M{} {} Q{x} {} {} {}" stroke="#2f2420" stroke-width="2.6" fill="none" stroke-linecap="round"/>"##, x - 10.0, ey - 2.0, ey - 12.0, x + 10.0, ey - 2.0));
            }
        }
        // Brows: natural arches, a little lower and thicker for Flat.
        let by = if flat { ey - 11.0 } else { ey - 15.0 };
        // The inner end a little lower than the outer arch.
        let (y0, y1) = if side < 0.0 { (by + 2.5, by + 1.0) } else { (by + 1.0, by + 2.5) };
        a(&format!(
            r##"<path d="M{} {y0} Q{x} {} {} {y1}" stroke="{hair}" stroke-width="{}" fill="none" stroke-linecap="round"/>"##,
            x - 10.0,
            by - 3.0,
            x + 10.0,
            if flat { 4.5 } else { 3.6 }
        ));
    }
    // Nose and mouth.
    if flat {
        a(&format!(r##"<path d="M128 132 Q125 142 129 145" stroke="{skin_sh}" stroke-width="2.4" fill="none" stroke-linecap="round"/>"##));
        a(r##"<path d="M117 157 Q128 166 139 157" stroke="#7a3b35" stroke-width="3" fill="none" stroke-linecap="round"/>"##);
    } else {
        a(&format!(r##"<path d="M127 130 Q123 146 127 148 Q131 150 134 147" stroke="{skin_sh}" stroke-width="2.2" fill="none" stroke-linecap="round"/>"##));
        a(&format!(r##"<path d="M115 158 Q128 154 141 158 Q128 168 115 158 Z" fill="{}"/><path d="M115 158 Q128 161 141 158" stroke="#7a3b35" stroke-width="1.6" fill="none" stroke-linecap="round"/>"##, if fem { "#c46a6f" } else { "#b8706b" }));
        a(r##"<ellipse cx="100" cy="148" rx="9" ry="5" fill="#e88a8a" opacity=".18"/><ellipse cx="156" cy="148" rx="9" ry="5" fill="#e88a8a" opacity=".18"/>"##);
    }
    // Hair in front: the hairline and fringe.
    match cut {
        "long" | "bob" => a(&format!(r#"<path d="M76 116 C72 70 100 52 128 52 C160 52 186 70 182 116 C170 92 150 80 128 80 C108 80 92 90 76 116 Z" {hairfill}/>"#)),
        "bun" => a(&format!(r#"<path d="M78 112 C76 70 102 56 128 56 C156 56 182 70 180 112 C168 90 150 82 128 82 C106 82 90 92 78 112 Z" {hairfill}/>"#)),
        "side" => a(&format!(r#"<path d="M76 116 C72 66 102 54 132 56 C164 58 186 76 180 112 C172 96 160 86 142 82 C130 92 104 96 84 104 Z" {hairfill}/>"#)),
        "crop" => a(&format!(r#"<path d="M80 108 C80 70 104 60 128 60 C152 60 176 70 176 108 C164 90 148 84 128 84 C108 84 92 90 80 108 Z" {hairfill}/>"#)),
        _ => a(&format!(r#"<path d="M78 112 C74 68 102 56 128 56 C154 56 182 68 178 112 C168 94 152 86 128 86 C104 86 88 94 78 112 Z" {hairfill}/>"#)),
    }
    if glasses {
        a(r##"<g fill="none" stroke="#2b2b33" stroke-width="2.4"><rect x="94" y="114" width="28" height="20" rx="8"/><rect x="134" y="114" width="28" height="20" rx="8"/><path d="M122 122 L134 122"/></g>"##);
    }
    a(extra);
    a("</g></svg>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SVG as a data URL (each in its own document: their ids repeat).
    fn data(svg: &str) -> String {
        use base64::Engine as _;
        format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg))
    }

    /// AWAK_SNAPSHOTS: a page with the same people in each style, to choose.
    #[test]
    fn three_styles_of_the_same_people() {
        let people = [("Rina", Gender::Female), ("Kai", Gender::Male), ("Akira", Gender::Male), ("Haruka", Gender::Female), ("Sam", Gender::Nonbinary), ("Dana", Gender::Female)];
        for s in [Style::Soft, Style::Flat, Style::Story] {
            let one = svg("Rina", Gender::Female, 0, s);
            assert!(one.starts_with("<svg") && one.ends_with("</svg>"));
        }
        let Ok(dir) = std::env::var("AWAK_SNAPSHOTS") else { return };
        let mut html = String::from("<html><body style=\"margin:0;padding:16px;background:#1b1d22;color:#ddd;font:14px sans-serif\">");
        for (s, label) in [(Style::Soft, "A · Soft realistic"), (Style::Flat, "B · Flat modern"), (Style::Story, "C · Storybook")] {
            html.push_str(&format!("<h3 style=\"margin:8px 0\">{label}</h3><div style=\"display:flex;gap:10px;margin-bottom:14px\">"));
            for (n, g) in people {
                html.push_str(&format!("<div style=\"text-align:center\"><img width=\"150\" src=\"{}\"><br>{n}</div>", data(&svg(n, g, 0, s))));
            }
            html.push_str(&format!("<div style=\"text-align:center\"><img width=\"150\" src=\"{}\"><br>Concierge</div></div>", data(&concierge(s))));
        }
        html.push_str("</body></html>");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(std::path::Path::new(&dir).join("portraits.html"), html);
        // The same, as data for a review page (the current style first).
        let mut rows = vec![serde_json::json!({"style": "current", "faces": people.iter().map(|(n, g)| serde_json::json!({"name": n, "src": data(&crate::avatar::svg(n, *g, 0))})).chain(std::iter::once(serde_json::json!({"name": "Concierge", "src": data(&crate::avatar::concierge_svg())}))).collect::<Vec<_>>()})];
        for (s, key) in [(Style::Soft, "soft"), (Style::Flat, "flat"), (Style::Story, "story")] {
            rows.push(serde_json::json!({"style": key, "faces": people.iter().map(|(n, g)| serde_json::json!({"name": n, "src": data(&svg(n, *g, 0, s))})).chain(std::iter::once(serde_json::json!({"name": "Concierge", "src": data(&concierge(s))}))).collect::<Vec<_>>()}));
        }
        let _ = std::fs::write(std::path::Path::new(&dir).join("portraits.json"), serde_json::to_string(&rows).unwrap());
    }
}
