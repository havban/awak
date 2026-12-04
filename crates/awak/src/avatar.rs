//! Crew avatars: an anime-style portrait drawn from shapes (no image files,
//! nothing to license). The face comes from the crew member's name and a
//! "look" number (bumped to reroll), so the hire form can preview exactly
//! the face they will get, and the web and desktop apps show the same one.

use crate::crew::Gender;

const SKIN: [(&str, &str); 5] = [
    ("#ffe3d1", "#f5c4ac"),
    ("#ffd9c2", "#eeb89c"),
    ("#f6cfb2", "#e0aa88"),
    ("#e8b996", "#cf9672"),
    ("#c98f6b", "#a8704f"),
];
const HAIR: [(&str, &str); 11] = [
    ("#2a2730", "#4a4555"),
    ("#4a3428", "#6e5040"),
    ("#7a4a2c", "#a06a44"),
    ("#e8c46a", "#f6dd94"),
    ("#c9ccd6", "#eceef4"),
    ("#f29bb8", "#ffc4d6"),
    ("#5a7fd6", "#8aaaf0"),
    ("#8a63c9", "#b393e6"),
    ("#c9453f", "#e8736b"),
    ("#3fa59a", "#6ccabe"),
    ("#1f2a44", "#3a4a70"),
];
const EYES: [&str; 8] = ["#3b6fd8", "#2f9a72", "#a0522d", "#7b4bc4", "#d0443c", "#d79a1e", "#2aa0c8", "#555a66"];
const CLOTH: [&str; 8] = ["#3b4a6b", "#2f5d50", "#6b3b4a", "#e8e8ee", "#2b2b33", "#c76b3a", "#4a5fa8", "#7a5aa0"];
const BG: [(&str, &str); 7] = [
    ("#ffe9d6", "#ffc9a8"),
    ("#e3f0ff", "#b9d4ff"),
    ("#e8ffe9", "#b7ecc0"),
    ("#f6e6ff", "#d7b9f5"),
    ("#fff6cc", "#ffe28a"),
    ("#ffe3ec", "#ffb9cf"),
    ("#dff7f6", "#a9e6e2"),
];

/// splitmix64: small, fast and the same everywhere.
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

/// The seed for a crew member: their name (case-insensitive) and look.
pub fn seed(name: &str, look: u32) -> u64 {
    let h = name.trim().to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    h.wrapping_add((look as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// The inbox's face: the Concierge, a crew-style portrait in a bellhop's
/// cap with a bow tie (the same face everywhere).
pub fn concierge_svg() -> String {
    concierge_with(CONCIERGE_LOOK)
}

fn concierge_with(look: u32) -> String {
    let base = svg("Concierge", Gender::Female, look);
    let cap = r##"<g transform="rotate(-9 128 58)"><path d="M96 44 L160 44 L156 72 L100 72 Z" fill="#c9453f"/><path d="M98 60 L158 60 L157 68 L99 68 Z" fill="#e8c46a"/><ellipse cx="128" cy="44" rx="32" ry="7" fill="#de5a50"/><path d="M96 72 L160 72" stroke="#8f2b26" stroke-width="3" stroke-linecap="round"/><circle cx="128" cy="38" r="4.5" fill="#e8c46a"/></g>"##;
    let tie = r##"<path d="M128 208 L106 196 L106 220 Z" fill="#c9453f"/><path d="M128 208 L150 196 L150 220 Z" fill="#c9453f"/><circle cx="128" cy="208" r="5" fill="#a8332d"/>"##;
    match base.rfind("</g>") {
        Some(i) => format!("{}{tie}{cap}{}", &base[..i], &base[i..]),
        None => base,
    }
}

/// The look (in svg's sense) the Concierge's face is drawn with.
const CONCIERGE_LOOK: u32 = 7;

/// The avatar as SVG: a round portrait, 256 px square.
pub fn svg(name: &str, gender: Gender, look: u32) -> String {
    let seed = seed(name, look);
    let mut r = Rng(seed);
    let (skin, skin_sh) = r.pick(&SKIN);
    let (hair, hair_hi) = r.pick(&HAIR);
    let eye = r.pick(&EYES);
    let cloth = r.pick(&CLOTH);
    let (bg1, bg2) = r.pick(&BG);
    let fem = gender == Gender::Female || (gender == Gender::Nonbinary && r.chance(0.5));
    // Non-binary crew can get any style; the others lean on the usual ones.
    let style = if gender == Gender::Nonbinary {
        r.pick(&["long", "bob", "twintails", "ponytail", "short", "spiky", "messy", "sidepart"])
    } else if fem {
        r.pick(&["long", "long", "bob", "twintails", "ponytail"])
    } else {
        r.pick(&["spiky", "messy", "sidepart", "short", "short"])
    };
    let glasses = r.chance(0.22);
    let ahoge = r.chance(0.35);
    let acc = r.pick(&["none", "none", "clip", "headphones", if fem { "ribbon" } else { "none" }]);
    let outfit = r.pick(&["blazer", "hoodie", if fem { "sailor" } else { "shirt" }, "turtleneck", "shirt"]);
    let mouth = r.pick(&["smile", "open", "cat", "small"]);

    let mut o = String::with_capacity(6000);
    let mut a = |s: &str| o.push_str(s);
    // Zoomed in on the face; the clip circle matches the view box.
    a(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="20 18 216 216">"#);
    a(&format!(
        r##"<defs><clipPath id="c"><circle cx="128" cy="126" r="108"/></clipPath><radialGradient id="bg" cx="50%" cy="35%" r="75%"><stop offset="0" stop-color="{bg1}"/><stop offset="1" stop-color="{bg2}"/></radialGradient><linearGradient id="iris" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1b1b2a"/><stop offset=".45" stop-color="{eye}"/><stop offset="1" stop-color="{eye}" stop-opacity=".75"/></linearGradient><linearGradient id="hair" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{hair_hi}"/><stop offset=".3" stop-color="{hair}"/></linearGradient></defs>"##
    ));
    a(r#"<g clip-path="url(#c)"><rect x="0" y="0" width="256" height="256" fill="url(#bg)"/>"#);
    // Hair behind the head.
    let hairfill = r#"fill="url(#hair)""#;
    match style {
        "long" => a(&format!(r#"<path d="M58 118 C52 60 92 34 128 34 C164 34 204 60 198 118 L206 236 C180 250 76 250 50 236 Z" {hairfill}/>"#)),
        "bob" => a(&format!(r#"<path d="M62 120 C56 62 94 36 128 36 C162 36 200 62 194 120 L198 188 C170 198 86 198 58 188 Z" {hairfill}/>"#)),
        "twintails" => a(&format!(
            r#"<path d="M66 96 C40 120 30 180 44 232 C60 214 70 170 78 130 Z" {hairfill}/><path d="M190 96 C216 120 226 180 212 232 C196 214 186 170 178 130 Z" {hairfill}/><path d="M66 116 C60 64 96 38 128 38 C160 38 196 64 190 116 L190 150 L66 150 Z" {hairfill}/>"#
        )),
        "ponytail" => a(&format!(
            r#"<path d="M150 60 C210 50 222 120 200 196 C194 160 186 120 160 96 Z" {hairfill}/><path d="M66 116 C60 64 96 38 128 38 C160 38 196 64 190 116 L190 140 L66 140 Z" {hairfill}/>"#
        )),
        _ => a(&format!(r#"<path d="M68 118 C62 66 96 40 128 40 C160 40 194 66 188 118 L186 132 L70 132 Z" {hairfill}/>"#)),
    }
    // Shoulders and outfit.
    a(&format!(r#"<path d="M40 256 C44 214 78 196 128 196 C178 196 212 214 216 256 Z" fill="{cloth}"/>"#));
    match outfit {
        "blazer" => a(r##"<path d="M108 198 L128 236 L148 198 Z" fill="#f4f4f8"/><path d="M122 206 L128 240 L134 206 L128 200 Z" fill="#c9453f"/><path d="M84 204 L112 198 L124 256 L96 256 Z M172 204 L144 198 L132 256 L160 256 Z" fill="#000" opacity=".12"/>"##),
        "hoodie" => a(r##"<path d="M86 202 C100 222 156 222 170 202 C160 196 96 196 86 202 Z" fill="#000" opacity=".15"/><path d="M116 214 L114 244 M140 214 L142 244" stroke="#f4f4f8" stroke-width="3" stroke-linecap="round"/>"##),
        "sailor" => a(r##"<path d="M78 204 L128 232 L178 204 L190 226 L128 256 L66 226 Z" fill="#2b3a66"/><path d="M70 214 L128 246 L186 214" stroke="#f4f4f8" stroke-width="3" fill="none"/><path d="M118 234 L128 252 L138 234 L128 240 Z" fill="#c9453f"/>"##),
        "turtleneck" => a(&format!(r##"<path d="M106 188 L150 188 L154 210 L102 210 Z" fill="{cloth}"/><path d="M104 200 L152 200" stroke="#000" stroke-opacity=".15" stroke-width="2"/>"##)),
        _ => a(r##"<path d="M104 196 L128 222 L152 196 L146 212 L128 230 L110 212 Z" fill="#f4f4f8"/>"##),
    }
    if outfit != "turtleneck" {
        a(&format!(
            r#"<path d="M112 170 L144 170 L146 202 C136 210 120 210 110 202 Z" fill="{skin}"/><path d="M112 176 C122 186 134 186 144 176 L144 186 C134 194 122 194 112 186 Z" fill="{skin_sh}"/>"#
        ));
    }
    // Ears, face, blush.
    a(&format!(
        r##"<ellipse cx="76" cy="138" rx="8" ry="12" fill="{skin}"/><ellipse cx="180" cy="138" rx="8" ry="12" fill="{skin}"/><path d="M78 112 C78 158 98 186 128 196 C158 186 178 158 178 112 C178 72 78 72 78 112 Z" fill="{skin}"/><ellipse cx="98" cy="160" rx="10" ry="5" fill="#ff7a8a" opacity=".35"/><ellipse cx="158" cy="160" rx="10" ry="5" fill="#ff7a8a" opacity=".35"/>"##
    ));
    // Big anime eyes: white, iris, pupil, two highlights, a heavy upper lash
    // with a flick at the outer corner, a light lower lash, and a brow.
    let ry: f64 = if fem { 15.0 } else { 12.0 };
    for (cx, sgn) in [(104.0f64, -1.0f64), (152.0, 1.0)] {
        let ox = cx + sgn * 15.0;
        let lash = if fem { 4 } else { 3 };
        a(&format!(
            r##"<ellipse cx="{cx}" cy="142" rx="12.5" ry="{eyew}" fill="#fff"/><ellipse cx="{ix}" cy="143" rx="10" ry="{ry}" fill="url(#iris)"/><ellipse cx="{ix}" cy="145" rx="4.5" ry="{pr:.1}" fill="#141420"/><circle cx="{h1x}" cy="136" r="3.6" fill="#fff"/><circle cx="{h2x}" cy="149" r="1.8" fill="#fff" opacity=".9"/><path d="M{lx} {ly} Q{cx} {lq} {ox} {lo} L{fx} {fy}" stroke="#1b1720" stroke-width="{lash}" fill="none" stroke-linecap="round"/><path d="M{bx1} {by} Q{cx} {bq} {bx2} {by}" stroke="#1b1720" stroke-width="1.4" fill="none" opacity=".6"/><path d="M{ex1} 118 Q{cx} 111 {ex2} 117" stroke="{hair}" stroke-width="3" fill="none" stroke-linecap="round"/>"##,
            eyew = ry + 1.0,
            ix = cx + sgn * 0.5,
            pr = ry * 0.45,
            h1x = cx - 4.0,
            h2x = cx + 4.0,
            lx = cx - sgn * 14.0,
            ly = 142.0 - ry + 3.0,
            lq = 142.0 - ry - 6.0,
            lo = 142.0 - ry + 4.0,
            fx = ox + sgn * 3.0,
            fy = 142.0 - ry + 1.0,
            bx1 = cx - 9.0,
            bx2 = cx + 9.0,
            by = 142.0 + ry + 1.0,
            bq = 142.0 + ry + 4.0,
            ex1 = cx - 12.0,
            ex2 = cx + 12.0,
        ));
    }
    a(&format!(r#"<path d="M127 160 L129 163" stroke="{skin_sh}" stroke-width="2" stroke-linecap="round"/>"#));
    a(match mouth {
        "smile" => r##"<path d="M118 174 Q128 181 138 174" stroke="#7a3b3b" stroke-width="2.4" fill="none" stroke-linecap="round"/>"##,
        "open" => r##"<path d="M119 172 Q128 186 137 172 Z" fill="#8a3a44"/><path d="M123 178 Q128 183 133 178 Q128 176 123 178 Z" fill="#f08a96"/>"##,
        "cat" => r##"<path d="M118 173 Q123 178 128 173 Q133 178 138 173" stroke="#7a3b3b" stroke-width="2.2" fill="none" stroke-linecap="round"/>"##,
        _ => r##"<path d="M123 175 Q128 178 133 175" stroke="#7a3b3b" stroke-width="2.2" fill="none" stroke-linecap="round"/>"##,
    });
    // Bangs and side locks.
    match style {
        "spiky" => a(&format!(
            r#"<path d="M66 124 C58 70 92 40 128 38 C166 36 200 66 190 124 L180 104 L172 126 L160 98 L150 122 L138 96 L126 120 L114 96 L104 122 L94 100 L84 126 L76 106 Z" {hairfill}/><path d="M84 60 L70 30 L100 52 Z M120 44 L124 14 L140 44 Z M160 52 L190 30 L176 64 Z" fill="{hair}"/>"#
        )),
        "messy" => a(&format!(
            r#"<path d="M66 126 C56 72 94 40 130 40 C168 40 200 70 190 126 C184 112 178 104 170 100 C172 112 168 120 162 126 C158 112 150 104 140 100 C142 112 136 120 128 124 C124 110 116 104 106 102 C108 112 104 120 96 126 C94 114 88 106 80 104 C80 114 74 120 66 126 Z" {hairfill}/>"#
        )),
        "sidepart" => a(&format!(r#"<path d="M68 128 C58 70 96 40 130 40 C166 40 198 70 188 126 C176 96 150 82 112 86 C104 100 90 114 68 128 Z" {hairfill}/>"#)),
        "short" => a(&format!(
            r#"<path d="M68 122 C60 70 94 42 128 42 C162 42 196 70 188 122 L178 106 L168 118 C160 100 146 96 136 108 C128 94 108 92 100 106 L90 96 L82 116 Z" {hairfill}/>"#
        )),
        _ => {
            a(&format!(
                r#"<path d="M70 132 C62 72 96 44 128 44 C160 44 194 72 186 132 L180 108 C176 118 170 122 164 124 L160 104 C154 116 146 120 138 122 L132 100 C126 114 116 120 106 122 L100 104 C96 116 90 122 82 126 L78 108 Z" {hairfill}/>"#
            ));
            if style == "long" || style == "bob" {
                a(&format!(
                    r#"<path d="M72 112 C66 150 70 186 80 206 C86 180 88 150 86 120 Z M184 112 C190 150 186 186 176 206 C170 180 168 150 170 120 Z" {hairfill}/>"#
                ));
            }
        }
    }
    // Strands and shine.
    a(r##"<g stroke="#000" stroke-opacity=".22" stroke-width="2" fill="none" stroke-linecap="round"><path d="M104 64 Q100 88 92 110"/><path d="M128 56 Q126 84 120 106"/><path d="M152 64 Q156 88 164 110"/></g><path d="M90 70 Q128 52 166 70" stroke="#fff" stroke-opacity=".35" stroke-width="6" fill="none" stroke-linecap="round"/>"##);
    if ahoge {
        a(&format!(r#"<path d="M128 44 C120 20 140 14 146 22 C136 20 132 28 132 44 Z" fill="{hair}"/>"#));
    }
    match acc {
        "clip" => a(r##"<path d="M160 84 L178 78 M162 92 L180 86" stroke="#ffd166" stroke-width="4" stroke-linecap="round"/>"##),
        "ribbon" => a(r##"<path d="M150 58 L172 46 L170 70 Z M150 58 L132 46 L136 70 Z" fill="#e84a6a"/><circle cx="151" cy="58" r="5" fill="#c9304e"/>"##),
        "headphones" => a(&format!(
            r##"<path d="M70 120 C64 52 192 52 186 120" stroke="#2b2b33" stroke-width="8" fill="none"/><rect x="60" y="112" width="18" height="34" rx="8" fill="#2b2b33"/><rect x="178" y="112" width="18" height="34" rx="8" fill="#2b2b33"/><rect x="64" y="118" width="6" height="22" rx="3" fill="{cloth}"/><rect x="186" y="118" width="6" height="22" rx="3" fill="{cloth}"/>"##
        )),
        _ => {}
    }
    if glasses {
        a(r##"<g stroke="#2b2b33" stroke-width="3" fill="#fff" fill-opacity=".12"><rect x="86" y="126" width="36" height="30" rx="10"/><rect x="134" y="126" width="36" height="30" rx="10"/><path d="M122 138 L134 138" fill="none"/></g>"##);
    }
    a("</g></svg>");
    // Unique ids: several avatars share one web page.
    let u = format!("a{:x}", seed & 0xff_ffff);
    let mut out = o;
    for id in ["c", "bg", "iris", "hair"] {
        out = out.replace(&format!(r#"id="{id}""#), &format!(r#"id="{u}{id}""#)).replace(&format!("url(#{id})"), &format!("url(#{u}{id})"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_same_face_reroll_changes_it() {
        let a = svg("Rina", Gender::Female, 0);
        assert_eq!(a, svg("rina ", Gender::Female, 0), "the name decides the face");
        assert_ne!(a, svg("Rina", Gender::Female, 1), "a new look changes it");
        assert!(a.starts_with("<svg") && a.ends_with("</svg>"));
        // Ids are unique per avatar, so two on one page do not mix.
        let b = svg("Kai", Gender::Male, 0);
        let id = |s: &str| s.split(r#"<clipPath id=""#).nth(1).unwrap().split('"').next().unwrap().to_string();
        assert_ne!(id(&a), id(&b));
        assert!(!a.contains(r#"id="hair""#));
    }

    #[test]
    fn the_concierge_has_a_cap_and_a_bow_tie() {
        let svg = concierge_svg();
        assert!(svg.contains("#e8c46a") && svg.ends_with("</svg>") && svg.matches("<svg").count() == 1);
        // AWAK_SNAPSHOTS: written out to look at.
        if let Ok(dir) = std::env::var("AWAK_SNAPSHOTS") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(std::path::Path::new(&dir).join("concierge.svg"), &svg);
            if std::env::var("AWAK_CONCIERGE_LOOKS").is_ok() {
                for look in 0..24 {
                    let _ = std::fs::write(std::path::Path::new(&dir).join(format!("look-{look}.svg")), concierge_with(look));
                }
            }
        }
    }

}
