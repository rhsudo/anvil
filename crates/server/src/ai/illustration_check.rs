//! The render check for a model-written illustration (G8), in Rust: what the donor's hidden browser window did
//! (`validateSvgIllustrationInBrowser` with the player's `parse`/`geometry`/`validate`), with usvg and resvg.
//!
//! Each frame is parsed against the player's allowlist and measured at the reader's pane size (440 px wide): text
//! outside the canvas, text under 11.5 px, overlapping labels, selectable entities empty or outside the canvas, and
//! entities that move between frames. The frames are then drawn (light theme) and tiled six to a 880 px contact
//! sheet, labelled, for the critic.
//!
//! Deviations from the donor: no transition-midpoint shots (they need the player's Web Animations), and the
//! geometry is measured once rather than again in the dark theme (only colours change there). The fonts are the
//! system's (`fontdb`), so label widths can differ slightly from a browser's.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use resvg::tiny_skia::{Pixmap, PixmapPaint, Transform};
use resvg::usvg::{self, Node, Rect, fontdb};
use serde_json::Value;

/// The pane the reader sees the picture in, and the smallest label it may show.
const PANE_WIDTH: f32 = 440.0;
const PANE_MAX_HEIGHT: f32 = 480.0;
const MIN_TEXT_PX: f32 = 11.5;
/// Tiles per contact sheet, and the label strip above each.
const PER_SHEET: usize = 6;
const LABEL_HEIGHT: u32 = 64;
const MAX_SHEET_BYTES: usize = 5_000_000;

const ELEMENTS: &str = "svg g path rect circle ellipse line polyline polygon text tspan defs marker clippath \
    lineargradient radialgradient stop title desc";
const ATTRIBUTES: &str = "xmlns id viewbox preserveaspectratio transform x y x1 y1 x2 y2 cx cy r rx ry width height \
    d points fill fill-opacity fill-rule stroke stroke-width stroke-opacity stroke-linecap stroke-linejoin \
    stroke-dasharray stroke-dashoffset opacity font-size font-weight text-anchor dominant-baseline \
    alignment-baseline dx dy marker-end marker-start marker-mid markerwidth markerheight markerunits refx refy orient \
    clippathunits clip-path gradientunits gradienttransform offset stop-color stop-opacity data-motion-id \
    data-entity-id data-relationship-id role aria-label aria-hidden vector-effect";

/// The player's light theme (`svg-illustration-document.ts`), which the critic sees.
const LIGHT: [(&str, &str); 8] = [
    ("--paper", "#fcfcfd"),
    ("--ink", "#242a35"),
    ("--muted", "#626b7b"),
    ("--line", "#7a8596"),
    ("--accent", "#345fc1"),
    ("--success", "#33764a"),
    ("--warning", "#95600c"),
    ("--danger", "#b33f3f"),
];

/// A drawn contact sheet, PNG.
pub type Sheet = Vec<u8>;

static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    // fontdb's default sans-serif is Arial, which Linux often lacks.
    let installed = |name: &str| {
        db.faces()
            .any(|f| f.families.iter().any(|(n, _)| n == name))
    };
    if let Some(family) = ["Helvetica", "Arial", "DejaVu Sans", "Liberation Sans"]
        .into_iter()
        .find(|f| installed(f))
    {
        db.set_sans_serif_family(family);
    }
    Arc::new(db)
});

fn options() -> usvg::Options<'static> {
    usvg::Options {
        font_family: "sans-serif".into(),
        fontdb: FONTS.clone(),
        ..Default::default()
    }
}

/// One frame, parsed and made measurable.
struct Frame {
    /// Scenario and frame, from 0.
    at: (usize, usize),
    label: String,
    tree: usvg::Tree,
    /// usvg id → entity id, for the selectable groups.
    entities: HashMap<String, String>,
}

/// Checks a normalized illustration (`anvil_core::ai::illustration::normalize`) and draws its contact sheets. Fails with
/// the donor's message ("SVG illustration validation: …", at most 12 issues) when the picture is not fit to show.
pub fn check(illustration: &Value) -> Result<Vec<Sheet>, String> {
    if FONTS.is_empty() {
        return Err("No fonts are installed to measure the illustration's labels.".into());
    }
    let declared = Declared::of(&illustration["exploration"]);
    let mut extent: Option<(f32, f32)> = None;
    let mut frames = vec![];
    for (s, scenario) in illustration["scenarios"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        for (i, frame) in scenario["frames"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let svg = frame["svg"].as_str().unwrap_or_default();
            let (themed, entities, size) = parse(svg, &declared, &mut extent)
                .map_err(|e| format!("SVG illustration validation: {e}"))?;
            let tree = usvg::Tree::from_str(&themed, &options())
                .map_err(|e| format!("SVG illustration validation: Invalid SVG XML ({e})"))?;
            debug_assert_eq!((tree.size().width(), tree.size().height()), size);
            frames.push(Frame {
                at: (s, i),
                label: format!(
                    "Scenario {}: {} · Frame {}: {}",
                    s + 1,
                    scenario["title"].as_str().unwrap_or_default(),
                    i + 1,
                    frame["title"].as_str().unwrap_or_default()
                ),
                tree,
                entities,
            });
        }
    }
    let Some((width, height)) = extent else {
        return Err("SVG illustration validation: No SVG".into());
    };
    let scale = (PANE_WIDTH / width).min(PANE_MAX_HEIGHT.min(PANE_WIDTH * height / width) / height);
    let mut issues = vec![];
    let mut positions: HashMap<String, Rect> = HashMap::new();
    for frame in &frames {
        let (s, i) = frame.at;
        for message in geometry(frame, width, height, scale) {
            issues.push(format!("Scenario {}, frame {}: {message}", s + 1, i + 1));
        }
        for (id, b) in bounds(frame) {
            match positions.get(&id) {
                Some(p)
                    if [
                        (b.x() - p.x()),
                        (b.y() - p.y()),
                        (b.width() - p.width()),
                        (b.height() - p.height()),
                    ]
                    .iter()
                    .any(|d| d.abs() * scale > 1.0) =>
                {
                    issues.push(format!(
                        "Keep participant geometry stable across frames: {id}"
                    ))
                }
                Some(_) => {}
                None => {
                    positions.insert(id, b);
                }
            }
        }
    }
    if !issues.is_empty() {
        issues.truncate(12);
        return Err(format!(
            "SVG illustration validation: {}",
            issues.join("; ")
        ));
    }
    sheets(&frames, width, height, scale)
}

/// The exploration's declared ids, which every frame must draw exactly once.
#[derive(Default)]
struct Declared {
    entities: Vec<String>,
    relationships: Vec<String>,
}

impl Declared {
    fn of(exploration: &Value) -> Declared {
        let ids = |key: &str| {
            exploration[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e["id"].as_str().map(str::to_string))
                .collect()
        };
        Declared {
            entities: ids("entities"),
            relationships: ids("relationships"),
        }
    }

    fn any(&self) -> bool {
        !self.entities.is_empty()
    }

    fn contains(&self, id: &str) -> bool {
        self.entities
            .iter()
            .chain(&self.relationships)
            .any(|e| e == id)
    }
}

/// A frame ready for usvg, its entity ids by usvg id, and its viewBox size.
type Parsed = (String, HashMap<String, String>, (f32, f32));

/// The player's `parse`: the structure checks. Returns the frame ready for usvg (theme colours substituted, a default
/// text colour and font, an id on each selectable entity group), its entity ids by usvg id, and its viewBox size.
fn parse(
    svg: &str,
    declared: &Declared,
    extent: &mut Option<(f32, f32)>,
) -> Result<Parsed, String> {
    let doc = roxmltree::Document::parse(svg).map_err(|_| "Invalid SVG XML".to_string())?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NS) {
        return Err("Invalid SVG XML".into());
    }
    let view: Vec<f32> = root
        .attribute("viewBox")
        .unwrap_or_default()
        .split([' ', ',', '\t', '\n'])
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().unwrap_or(f32::NAN))
        .collect();
    let range = |v: f32, lo: f32, hi: f32| (lo..=hi).contains(&v);
    if view.len() != 4
        || view.iter().any(|n| !n.is_finite())
        || view[0] != 0.0
        || view[1] != 0.0
        || !range(view[2], 300.0, 900.0)
        || !range(view[3], 140.0, 600.0)
    {
        return Err("Use viewBox=\"0 0 width height\", width 300–900, height 140–600".into());
    }
    let size = (view[2], view[3]);
    if extent.is_some_and(|e| e != size) {
        return Err("All scenarios and frames must use the same viewBox".into());
    }
    *extent = Some(size);
    let (elements, attributes): (HashSet<&str>, HashSet<&str>) = (
        ELEMENTS.split_whitespace().collect(),
        ATTRIBUTES.split_whitespace().collect(),
    );
    let (mut ids, mut motion, mut count) = (HashSet::new(), HashSet::new(), 0);
    for el in root.descendants().filter(|n| n.is_element()) {
        count += 1;
        if count > 1000 {
            return Err("Keep each frame below 1,000 SVG elements".into());
        }
        let name = el.tag_name().name();
        if el.tag_name().namespace() != Some(SVG_NS)
            || !elements.contains(name.to_lowercase().as_str())
        {
            return Err(format!("Unsupported SVG element: {name}"));
        }
        for a in el.attributes() {
            // roxmltree keeps a prefix in the namespace, not the name: `xlink:href` arrives as `href`.
            let full = match a.namespace() {
                Some(ns) if ns != SVG_NS => format!("{ns}:{}", a.name()),
                _ => a.name().to_string(),
            };
            if !attributes.contains(full.to_lowercase().as_str()) {
                return Err(format!("Unsupported SVG attribute: {}", a.name()));
            }
            if !local_reference_only(a.value()) {
                return Err("Only local SVG references are supported".into());
            }
        }
        if let Some(id) = el.attribute("id")
            && !ids.insert(id)
        {
            return Err(format!("Duplicate SVG id: {id}"));
        }
        if let Some(key) = el.attribute("data-motion-id") {
            let nested = el
                .ancestors()
                .skip(1)
                .any(|p| p.attribute("data-motion-id").is_some());
            if !motion.insert(key) || nested {
                return Err("Motion IDs must be unique and not nested".into());
            }
        }
    }
    // Selectable groups get an id usvg keeps, so their drawn bounds can be measured.
    let mut inserts: Vec<(usize, String)> = vec![];
    let mut entities = HashMap::new();
    if declared.any() {
        for (list, attribute) in [
            (&declared.entities, "data-entity-id"),
            (&declared.relationships, "data-relationship-id"),
        ] {
            for item in list {
                let matches: Vec<_> = root
                    .descendants()
                    .filter(|e| e.attribute(attribute) == Some(item.as_str()))
                    .collect();
                if matches.len() != 1 {
                    return Err(format!(
                        "Each frame must contain exactly one {attribute}=\"{item}\" group"
                    ));
                }
                let el = matches[0];
                let nested = el.ancestors().skip(1).any(|p| {
                    p.attribute("data-entity-id").is_some()
                        || p.attribute("data-relationship-id").is_some()
                });
                if el.tag_name().name() != "g" || nested {
                    return Err("Selectable groups must be g elements and cannot nest".into());
                }
                if attribute == "data-entity-id" {
                    let usvg_id = match el.attribute("id") {
                        Some(id) => id.to_string(),
                        None => {
                            let id = format!("anvil-entity-{item}");
                            inserts.push((el.range().start + 2, format!(" id=\"{id}\"")));
                            id
                        }
                    };
                    entities.insert(usvg_id, item.clone());
                }
            }
        }
        for el in root.descendants() {
            let id = el
                .attribute("data-entity-id")
                .or(el.attribute("data-relationship-id"));
            if id.is_some_and(|id| !declared.contains(id)) {
                return Err("Undeclared diagram identity".into());
            }
        }
    }
    // The theme: the player's CSS sets text without a fill to ink, and the font family; usvg reads neither.
    let mut root_extra = String::from(" font-family=\"sans-serif\"");
    if root.attribute("fill").is_none() {
        root_extra.push_str(" fill=\"var(--ink)\"");
    }
    inserts.push((root.range().start + 4, root_extra));
    inserts.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let mut out = svg.to_string();
    for (at, text) in inserts {
        out.insert_str(at, &text);
    }
    for (name, colour) in LIGHT {
        out = out.replace(&format!("var({name})"), colour);
    }
    Ok((out, entities, size))
}

const SVG_NS: &str = "http://www.w3.org/2000/svg";

/// `url(…)` may only point inside the frame: the donor's `/url\s*\(/i` is allowed only as `/^url\(#[\w-]+\)$/`.
fn local_reference_only(value: &str) -> bool {
    let lower = value.to_lowercase();
    let has_url = lower
        .match_indices("url")
        .any(|(at, _)| lower[at + 3..].trim_start().starts_with('('));
    if !has_url {
        return true;
    }
    value
        .strip_prefix("url(#")
        .and_then(|r| r.strip_suffix(')'))
        .is_some_and(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

/// Every text node with its visible text, in document order.
fn texts(group: &usvg::Group, out: &mut Vec<(String, Rect, f32)>) {
    for node in group.children() {
        match node {
            Node::Group(g) => texts(g, out),
            Node::Text(t) => {
                let content: String = t.chunks().iter().map(|c| c.text()).collect();
                let ts = t.abs_transform();
                let stretch = (ts.sx * ts.sx + ts.ky * ts.ky).sqrt();
                let size = t
                    .chunks()
                    .iter()
                    .flat_map(|c| c.spans())
                    .map(|s| s.font_size().get())
                    .fold(f32::INFINITY, f32::min);
                out.push((content, t.abs_bounding_box(), size * stretch));
            }
            _ => {}
        }
    }
}

/// The player's `geometry`, in viewBox units scaled to the pane.
fn geometry(frame: &Frame, width: f32, height: f32, scale: f32) -> Vec<String> {
    let mut issues = vec![];
    let mut found = vec![];
    texts(frame.tree.root(), &mut found);
    found.retain(|(text, _, _)| !text.trim().is_empty());
    let slack = 1.0 / scale;
    let clip = |t: &str, n: usize| t.chars().take(n).collect::<String>();
    for (text, b, size) in &found {
        if b.left() < -slack
            || b.top() < -slack
            || b.right() > width + slack
            || b.bottom() > height + slack
        {
            issues.push(format!("Text outside canvas: {}", clip(text, 70)));
        }
        let px = size * scale;
        if px < MIN_TEXT_PX {
            issues.push(format!(
                "Text too small at pane size ({px:.1}px): {}",
                clip(text, 60)
            ));
        }
    }
    let overlap = 3.0 / scale;
    for a in 0..found.len() {
        for b in a + 1..found.len() {
            let (x, y) = (found[a].1, found[b].1);
            if x.right().min(y.right()) - x.left().max(y.left()) > overlap
                && x.bottom().min(y.bottom()) - x.top().max(y.top()) > overlap
            {
                issues.push(format!(
                    "Overlapping labels: {} / {}",
                    clip(&found[a].0, 35),
                    clip(&found[b].0, 35)
                ));
            }
        }
    }
    let present: HashSet<String> = bounds(frame).iter().map(|(id, _)| id.clone()).collect();
    for (id, b) in bounds(frame) {
        if b.width() <= 0.0
            || b.height() <= 0.0
            || b.x() < 0.0
            || b.y() < 0.0
            || b.right() > width + 1.0
            || b.bottom() > height + 1.0
        {
            issues.push(format!("Selectable entity outside canvas or empty: {id}"));
        }
    }
    // An entity group usvg dropped drew nothing.
    for id in frame.entities.values() {
        if !present.contains(id) {
            issues.push(format!("Selectable entity outside canvas or empty: {id}"));
        }
    }
    issues.truncate(15);
    issues
}

/// Each selectable entity's drawn bounds, by entity id.
fn bounds(frame: &Frame) -> Vec<(String, Rect)> {
    fn walk(
        group: &usvg::Group,
        entities: &HashMap<String, String>,
        out: &mut Vec<(String, Rect)>,
    ) {
        for node in group.children() {
            if let Node::Group(g) = node {
                if let Some(id) = entities.get(g.id())
                    && let Some(b) = g.abs_bounding_box()
                {
                    out.push((id.clone(), b));
                }
                walk(g, entities, out);
            }
        }
    }
    let mut out = vec![];
    walk(frame.tree.root(), &frame.entities, &mut out);
    out
}

/// Draws the frames at pane size and tiles them, labelled, six to a sheet (two columns of 440 px).
fn sheets(frames: &[Frame], width: f32, height: f32, scale: f32) -> Result<Vec<Sheet>, String> {
    let tile_w = PANE_WIDTH as u32;
    let tile_h = (height * scale).ceil() as u32;
    let fail = |e: &str| format!("Illustration contact sheet: {e}");
    let mut out = vec![];
    for page in frames.chunks(PER_SHEET) {
        let rows = page.len().div_ceil(2) as u32;
        let mut sheet =
            Pixmap::new(tile_w * 2, rows * (tile_h + LABEL_HEIGHT)).ok_or_else(|| fail("size"))?;
        sheet.fill(resvg::tiny_skia::Color::WHITE);
        for (n, frame) in page.iter().enumerate() {
            let (x, y) = (
                (n as u32 % 2) * tile_w,
                (n as u32 / 2) * (tile_h + LABEL_HEIGHT),
            );
            let label = label(&frame.label, tile_w)?;
            sheet.draw_pixmap(
                x as i32,
                y as i32,
                label.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
            let mut tile = Pixmap::new(tile_w, tile_h).ok_or_else(|| fail("size"))?;
            tile.fill(resvg::tiny_skia::Color::from_rgba8(0xfc, 0xfc, 0xfd, 0xff));
            let offset = ((tile_w as f32 - width * scale) / 2.0).max(0.0);
            resvg::render(
                &frame.tree,
                Transform::from_row(scale, 0.0, 0.0, scale, offset, 0.0),
                &mut tile.as_mut(),
            );
            sheet.draw_pixmap(
                x as i32,
                (y + LABEL_HEIGHT) as i32,
                tile.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        let png = sheet.encode_png().map_err(|e| fail(&e.to_string()))?;
        if png.len() > MAX_SHEET_BYTES {
            return Err("Illustration contact sheet exceeds image size limit".into());
        }
        out.push(png);
    }
    Ok(out)
}

/// A tile's label strip.
fn label(text: &str, width: u32) -> Result<Pixmap, String> {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{LABEL_HEIGHT}\">\
         <text x=\"8\" y=\"22\" font-size=\"13\" font-family=\"sans-serif\" fill=\"#242a35\">{escaped}</text></svg>"
    );
    let tree = usvg::Tree::from_str(&svg, &options()).map_err(|e| e.to_string())?;
    let mut strip = Pixmap::new(width, LABEL_HEIGHT).ok_or("label size")?;
    resvg::render(&tree, Transform::identity(), &mut strip.as_mut());
    Ok(strip)
}
