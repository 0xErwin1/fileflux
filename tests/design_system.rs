//! Design-system guard: every artboard under `design/` may only draw what
//! `design/system.md` documents.
//!
//! `design/system.md` is the library the app and the artboards share
//! (odd/tasks/usage-treemap.md, S7: nothing is drawn that the system does not
//! define). This test turns that rule into a check that runs with
//! `cargo test`, so CI enforces it without a separate script:
//!
//! * **(a) Component index.** A `data-component="X"` must name an entry of the
//!   "Artboard component names" table at the end of `design/system.md`.
//! * **(b) Named structure.** In a design that adopted `data-component`, every
//!   *control* (`button`, `a`, `input`, `select`, `textarea`, `label`,
//!   `summary`, `details`, `dialog`, or any element carrying `role` or
//!   `aria-label`) and every *top-level region* (a direct child of `<body>`)
//!   must carry `data-component`. `<svg>` internals are excluded, and so are
//!   the layout wrappers, table/cell `div`s and text `span`s nested inside a
//!   named component: those inherit the identity of the component that owns
//!   them. This is the pragmatic line the artboards can hold to; it still
//!   catches a screen that invents a shell, a control or a panel of its own.
//! * **(c) Colour.** Every colour literal in a `<style>` block or a `style="…"`
//!   attribute (hex, `rgb`/`rgba`, `hsl`/`hsla`) must be a value listed in the
//!   colour-token tables of `design/system.md`. `var(--token)` references and
//!   keywords are always fine. `@font-face` payloads embedded as base64
//!   `url(data:…)` and CSS comments are skipped. A mixed or derived colour is
//!   not exempt: a value that is not a token is a value the system does not
//!   define, so it is added to `design/system.md` first.
//! * **(d) Faces.** A `font-family` (declaration, `font` shorthand or
//!   attribute) may only name a face documented under Typography, plus the
//!   generic CSS families every face list falls back to. Custom properties
//!   used in a font context (`--ui`, `--mono`) are resolved and checked too.
//!
//! **Scope.** The strict checks (b)–(d) run only on a design that adopted the
//! convention: one of its artboards uses `data-component`, or its `design.json`
//! mentions it. `design/refined-usage` is the only such design today;
//! `design/app-icon` and `design/file-explorer` predate the rule, so they get
//! only the index check (a), which is vacuous for them. `design/system.html` is
//! the system's own specimen page: it shows raw token values and swatches on
//! purpose, so it is not an artboard and is not scanned.
//!
//! Every failure names the file, the offending value or element, and the fix.

#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unwrap_used
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// What a violation tells the reader to do next.
const FIX: &str =
    "add it to design/system.md as a documented token/component first, or use an existing one";

/// Generic CSS families and CSS-wide keywords: not faces, and not documented
/// one by one in `design/system.md`.
const GENERIC_FAMILIES: [&str; 18] = [
    "serif",
    "sans-serif",
    "monospace",
    "cursive",
    "fantasy",
    "system-ui",
    "ui-monospace",
    "ui-sans-serif",
    "ui-serif",
    "ui-rounded",
    "math",
    "emoji",
    "fangsong",
    "inherit",
    "initial",
    "unset",
    "revert",
    "revert-layer",
];

/// Elements the browser never paints, so they carry no design identity.
const INVISIBLE: [&str; 9] = [
    "head", "script", "style", "template", "link", "meta", "title", "html", "body",
];

/// Elements that are controls wherever they appear in `<body>`.
const CONTROLS: [&str; 9] = [
    "a", "button", "details", "dialog", "input", "label", "select", "summary", "textarea",
];

/// Elements that never open a new element scope.
const VOID_ELEMENTS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// The three parts of `design/system.md` the guard reads.
#[derive(Debug, Default)]
struct System {
    /// Names from the "Artboard component names" table.
    components: BTreeSet<String>,
    /// Normalised values from every colour-token row.
    colours: BTreeSet<String>,
    /// Lowercased faces from the Typography "Faces" paragraph.
    faces: BTreeSet<String>,
}

#[derive(Debug)]
struct Attribute {
    name: String,
    value: String,
    /// Byte offset of the value in the document.
    offset: usize,
}

#[derive(Debug)]
struct Element {
    name: String,
    attrs: Vec<Attribute>,
    /// Byte offset of the `<` that opens the tag.
    offset: usize,
    /// Names of the enclosing elements, outermost first.
    ancestors: Vec<String>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&Attribute> {
        self.attrs.iter().find(|attribute| attribute.name == name)
    }
}

/// A stretch of the document that holds CSS: a `<style>` block or a `style`
/// attribute value.
#[derive(Debug)]
struct Region<'a> {
    text: &'a str,
    base: usize,
    what: &'static str,
}

/// A design directory under `design/` and whether it adopted `data-component`.
#[derive(Debug)]
struct Design {
    name: String,
    adopted: bool,
    artboards: Vec<PathBuf>,
}

#[test]
fn artboards_only_use_what_the_design_system_documents() {
    let root = repo_root();
    let violations = check_design(&root);
    assert!(violations.is_empty(), "{}", report(&root, &violations));
}

#[test]
fn an_undocumented_component_is_rejected() {
    let (scratch, root) = design_copy("component");
    inject(
        &root,
        "refined-usage",
        "06-cleanup-tab.html",
        "<div data-component=\"invented-widget\">probe</div>",
    );
    let violations = check_design(&root);
    assert!(
        violations
            .iter()
            .any(|line| line.contains("invented-widget") && line.contains(FIX)),
        "an unknown data-component must be rejected:\n{:#?}",
        violations
    );
    drop(scratch);
}

#[test]
fn an_undocumented_colour_is_rejected() {
    let (scratch, root) = design_copy("colour");
    inject(
        &root,
        "refined-usage",
        "05-treemap-panel.html",
        "<style>.design-guard-probe{background:#123456}</style>",
    );
    let violations = check_design(&root);
    assert!(
        violations
            .iter()
            .any(|line| line.contains("#123456") && line.contains(FIX)),
        "an undeclared colour literal must be rejected:\n{:#?}",
        violations
    );
    drop(scratch);
}

#[test]
fn an_undocumented_face_is_rejected() {
    let (scratch, root) = design_copy("face");
    inject(
        &root,
        "refined-usage",
        "02-table-first.html",
        "<style>.design-guard-probe{font-family:\"Comic Sans\",sans-serif}\
         .design-guard-probe-var{font-family:var(--probe)}\
         :root{--probe:\"Bogus Face\",serif}</style>",
    );
    let violations = check_design(&root);
    assert!(
        violations
            .iter()
            .any(|line| line.contains("Comic Sans") && line.contains(FIX)),
        "an undocumented face must be rejected:\n{:#?}",
        violations
    );
    assert!(
        violations
            .iter()
            .any(|line| line.contains("Bogus Face") && line.contains(FIX)),
        "a face reached through a custom property must be rejected:\n{:#?}",
        violations
    );
    drop(scratch);
}

#[test]
fn an_untagged_control_is_rejected() {
    let (scratch, root) = design_copy("control");
    inject(
        &root,
        "refined-usage",
        "04-details-panel.html",
        "<button class=\"probe\">Go</button>",
    );
    let violations = check_design(&root);
    assert!(
        violations
            .iter()
            .any(|line| line.contains("<button class=\"probe\">") && line.contains(FIX)),
        "an untagged control must be rejected:\n{:#?}",
        violations
    );
    drop(scratch);
}

#[test]
fn a_conforming_artboard_passes() {
    let scratch = scratch("conforming");
    let root = scratch.0.join("repo");
    let design = root.join("design").join("refined-usage");
    fs::create_dir_all(&design).expect("the fixture design directory is created");
    fs::copy(
        repo_root().join("design").join("system.md"),
        root.join("design").join("system.md"),
    )
    .expect("the system.md fixture is copied");
    fs::write(
        design.join("design.json"),
        "{\"brief\":\"every element carries data-component naming an entry of system.md\"}",
    )
    .expect("the fixture design.json is written");
    fs::write(
        design.join("01-conforming.html"),
        "<!doctype html>\n<html><head><style>\n\
         :root{--ui:Archivo,system-ui,sans-serif;--mono:\"JetBrains Mono\",ui-monospace,monospace}\n\
         .wrap{background:var(--desk);color:var(--foreground);font:500 13px/18px var(--ui)}\n\
         .mono{font-family:var(--mono)}\n\
         .picked{background:rgba(157,177,255,.12);color:#F7F4F7}\n\
         </style></head>\n<body>\n\
         <main class=\"wrap\" data-component=\"island\">\n\
         <div class=\"mono\" data-component=\"breadcrumb\">/tmp</div>\n\
         <button class=\"picked\" data-component=\"icon-button\">Go</button>\n\
         </main>\n</body></html>\n",
    )
    .expect("the conforming artboard is written");
    // The specimen page is not an artboard: raw values and odd names are its point.
    fs::write(
        root.join("design").join("system.html"),
        "<html><body><div data-component=\"specimen\" style=\"background:#123456\"></div></body></html>",
    )
    .expect("the specimen page is written");
    let violations = check_design(&root);
    assert!(
        violations.is_empty(),
        "a conforming artboard must pass:\n{:#?}",
        violations
    );
    drop(scratch);
}

#[test]
fn a_design_that_never_adopted_data_component_is_only_index_checked() {
    let scratch = scratch("legacy");
    let root = scratch.0.join("repo");
    let design = root.join("design").join("legacy");
    fs::create_dir_all(&design).expect("the legacy design directory is created");
    fs::copy(
        repo_root().join("design").join("system.md"),
        root.join("design").join("system.md"),
    )
    .expect("the system.md fixture is copied");
    fs::write(design.join("design.json"), "{\"title\":\"Legacy\"}")
        .expect("the legacy design.json is written");
    fs::write(
        design.join("01-legacy.html"),
        "<html><body><div class=\"app\"><button class=\"go\">Go</button>\
         <span class=\"odd\" style=\"color:#123456\">x</span></div></body></html>",
    )
    .expect("the legacy artboard is written");
    let violations = check_design(&root);
    assert!(
        violations.is_empty(),
        "a design that predates data-component keeps only the index check:\n{:#?}",
        violations
    );
    fs::write(
        design.join("02-legacy.html"),
        "<html><body><div class=\"app\" data-component=\"not-indexed\">x</div></body></html>",
    )
    .expect("the second legacy artboard is written");
    let violations = check_design(&root);
    assert!(
        violations
            .iter()
            .any(|line| line.contains("not-indexed") && line.contains(FIX)),
        "the index check runs even in a design that predates data-component:\n{:#?}",
        violations
    );
    drop(scratch);
}

fn check_design(root: &Path) -> Vec<String> {
    let system = read_system(root);
    let mut violations = Vec::new();
    for design in designs(root) {
        for artboard in &design.artboards {
            check_artboard(&system, root, artboard, design.adopted, &mut violations);
        }
    }
    violations
}

fn check_artboard(
    system: &System,
    root: &Path,
    artboard: &Path,
    strict: bool,
    violations: &mut Vec<String>,
) {
    let file = display(artboard, root);
    let html =
        fs::read_to_string(artboard).unwrap_or_else(|error| panic!("{file} is readable: {error}"));
    let elements = elements(&html);

    // (a) Every data-component names an entry of the index, in every design.
    for element in &elements {
        let Some(attribute) = element.attr("data-component") else {
            continue;
        };
        if system.components.contains(&attribute.value) {
            continue;
        }
        violations.push(format!(
            "{file}:{}: <{}> names data-component=\"{}\", which the component index of \
             design/system.md does not list — {FIX}",
            line_of(&html, attribute.offset),
            element.name,
            attribute.value
        ));
    }

    if !strict {
        return;
    }

    // (b) Controls and top-level regions name their component.
    for element in &elements {
        if INVISIBLE.contains(&element.name.as_str())
            || element.attr("data-component").is_some()
            || element.ancestors.iter().any(|name| name == "svg")
            || !element.ancestors.iter().any(|name| name == "body")
        {
            continue;
        }
        let region = element
            .ancestors
            .last()
            .is_some_and(|parent| parent == "body");
        let control = CONTROLS.contains(&element.name.as_str())
            || element.attr("role").is_some()
            || element.attr("aria-label").is_some();
        if !region && !control {
            continue;
        }
        let class = element
            .attr("class")
            .map(|attribute| format!(" class=\"{}\"", attribute.value))
            .unwrap_or_default();
        let role = if control {
            "is a control"
        } else {
            "is a top-level region"
        };
        violations.push(format!(
            "{file}:{}: <{}{}> {role} but carries no data-component naming an entry of \
             design/system.md — {FIX}",
            line_of(&html, element.offset),
            element.name,
            class
        ));
    }

    // (c) Every colour literal in CSS is a documented colour token.
    let mut reported: BTreeSet<String> = BTreeSet::new();
    for region in style_regions(&html) {
        for (value, offset) in colour_literals(region.text) {
            if system.colours.contains(&value) || !reported.insert(value.clone()) {
                continue;
            }
            violations.push(format!(
                "{file}:{}: colour `{value}` in {} is not a colour token in design/system.md — \
                 {FIX}",
                line_of(&html, region.base + offset),
                region.what
            ));
        }
    }

    // (d) Every family is a documented face.
    check_faces(system, &file, &html, violations);
}

fn check_faces(system: &System, file: &str, html: &str, violations: &mut Vec<String>) {
    let regions = style_regions(html);
    // Custom properties can hold a face list (`--ui`, `--mono`), and a font
    // declaration can reach it through `var()`; record the values first.
    let mut custom: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for region in &regions {
        for (property, value, offset) in declarations(region.text, region.base) {
            if let Some(name) = property.strip_prefix("--") {
                custom.entry(name.to_string()).or_insert((value, offset));
            }
        }
    }

    let mut used: BTreeSet<String> = BTreeSet::new();
    for region in &regions {
        for (property, value, offset) in declarations(region.text, region.base) {
            match property.as_str() {
                "font-family" => {
                    check_family_list(system, file, html, &value, offset, &mut used, violations);
                }
                "font" => {
                    if let Some(families) = shorthand_families(&value) {
                        check_family_list(
                            system, file, html, &families, offset, &mut used, violations,
                        );
                    }
                }
                _ => {}
            }
        }
    }
    for region in attribute_regions(html, "font-family", "a font-family attribute") {
        check_family_list(
            system,
            file,
            html,
            region.text,
            region.base,
            &mut used,
            violations,
        );
    }

    let mut pending: Vec<String> = used.into_iter().collect();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some((value, offset)) = custom.get(&name) {
            let mut nested = BTreeSet::new();
            check_family_list(system, file, html, value, *offset, &mut nested, violations);
            pending.extend(nested);
        }
    }
}

fn check_family_list(
    system: &System,
    file: &str,
    html: &str,
    value: &str,
    offset: usize,
    used: &mut BTreeSet<String>,
    violations: &mut Vec<String>,
) {
    for part in value.split(',') {
        let part = part.trim();
        let part = match part.strip_suffix("!important") {
            Some(rest) => rest.trim(),
            None => part,
        };
        if part.is_empty() {
            continue;
        }
        if let Some(name) = var_name(part) {
            used.insert(name);
            continue;
        }
        let name = part.trim_matches(|c| c == '"' || c == '\'').trim();
        if name.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if GENERIC_FAMILIES.contains(&lower.as_str()) || system.faces.contains(&lower) {
            continue;
        }
        violations.push(format!(
            "{file}:{}: font family \"{name}\" is not a documented face in design/system.md — \
             {FIX}",
            line_of(html, offset)
        ));
    }
}

fn read_system(root: &Path) -> System {
    let path = root.join("design").join("system.md");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} is readable: {error}", path.display()));
    parse_system(&text)
}

/// Read the three parts of `design/system.md` the guard enforces. The structure
/// is the contract: a missing table fails loudly instead of silently checking
/// nothing.
fn parse_system(text: &str) -> System {
    let lines: Vec<&str> = text.lines().collect();
    let mut system = System::default();
    let mut index_section = false;
    let mut index_header = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if line == "## Artboard component names" {
            index_section = true;
            index_header = true;
            i += 1;
            continue;
        }
        if index_section && line.starts_with("## ") {
            index_section = false;
            i += 1;
            continue;
        }
        if index_section {
            if line.starts_with('|') {
                let cells = table_cells(line);
                if index_header {
                    index_header = false;
                } else if !is_separator(&cells)
                    && let Some(name) = cells.first().and_then(|cell| code_span(cell))
                {
                    system.components.insert(name);
                }
            }
            i += 1;
            continue;
        }
        if line.starts_with("Faces (") {
            let mut j = i;
            while j < lines.len() && !lines[j].trim().is_empty() {
                for name in bold_names(lines[j]) {
                    system.faces.insert(name.to_ascii_lowercase());
                }
                j += 1;
            }
            i = j;
            continue;
        }
        if let Some((name, value)) = token_row(line)
            && name.starts_with("--")
            && looks_like_colour(&value)
        {
            system.colours.insert(normalise_colour(&value));
        }
        i += 1;
    }
    assert!(
        system.components.len() > 1,
        "design/system.md must keep its '## Artboard component names' table"
    );
    assert!(
        !system.colours.is_empty(),
        "design/system.md must keep its colour-token tables"
    );
    assert!(
        system.faces.len() > 1,
        "design/system.md must keep its Typography 'Faces' paragraph"
    );
    system
}

fn designs(root: &Path) -> Vec<Design> {
    let directory = root.join("design");
    let mut designs = Vec::new();
    let entries = fs::read_dir(&directory).expect("design/ is readable");
    for entry in entries {
        let entry = entry.expect("a design/ entry is readable");
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let mut artboards = Vec::new();
        for board in fs::read_dir(&path).expect("a design directory is readable") {
            let board = board.expect("an artboard is readable").path();
            if board.extension().and_then(|e| e.to_str()) == Some("html") {
                artboards.push(board);
            }
        }
        artboards.sort();
        if artboards.is_empty() {
            continue;
        }
        let mut adopted = false;
        if let Ok(meta) = fs::read_to_string(path.join("design.json")) {
            adopted |= meta.contains("data-component");
        }
        for board in &artboards {
            if let Ok(html) = fs::read_to_string(board) {
                adopted |= html.contains("data-component=");
            }
        }
        designs.push(Design {
            name: entry.file_name().to_string_lossy().into_owned(),
            adopted,
            artboards,
        });
    }
    designs.sort_by(|left, right| left.name.cmp(&right.name));
    designs
}

fn report(root: &Path, violations: &[String]) -> String {
    let mut out = String::new();
    push_line(
        &mut out,
        format_args!(
            "{} artboard value(s) are not in design/system.md:",
            violations.len()
        ),
    );
    for violation in violations {
        push_line(&mut out, format_args!("  {violation}"));
    }
    let skipped: Vec<String> = designs(root)
        .into_iter()
        .filter(|design| !design.adopted)
        .map(|design| format!("design/{}", design.name))
        .collect();
    push_line(
        &mut out,
        format_args!(
            "Scope: the named-element, colour and face checks run on the designs that adopted \
             data-component; {} predate that convention and only get the component-index check.",
            skipped.join(", ")
        ),
    );
    out
}

fn push_line(out: &mut String, line: std::fmt::Arguments<'_>) {
    out.write_fmt(line)
        .expect("writing into a String cannot fail");
    out.push('\n');
}

/// A scratch directory under the system temp dir, removed when dropped so the
/// test run leaves nothing behind.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("could not remove {}: {error}", self.0.display());
        }
    }
}

fn scratch(name: &str) -> Scratch {
    let directory =
        std::env::temp_dir().join(format!("fileflux-design-{name}-{}", std::process::id()));
    if directory.exists() {
        fs::remove_dir_all(&directory).expect("a stale scratch directory is removed");
    }
    fs::create_dir_all(&directory).expect("the scratch directory is created");
    Scratch(directory)
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Copy `design/` into a scratch repository and return it, so a test can
/// mutate an artboard without touching the working tree.
fn design_copy(name: &str) -> (Scratch, PathBuf) {
    let scratch = scratch(name);
    let root = scratch.0.join("repo");
    copy_tree(&repo_root().join("design"), &root.join("design"));
    (scratch, root)
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a copy target directory is created");
    for entry in fs::read_dir(from).expect("a copy source directory is readable") {
        let entry = entry.expect("a copy source entry is readable");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("a copied file is written");
        }
    }
}

/// Add `fragment` to an artboard inside the scratch copy.
fn inject(root: &Path, design: &str, board: &str, fragment: &str) -> PathBuf {
    let path = root.join("design").join(design).join(board);
    let html = fs::read_to_string(&path).expect("the fixture artboard is readable");
    let patched = match html.rfind("</body>") {
        Some(position) => format!("{}{fragment}{}", &html[..position], &html[position..]),
        None => format!("{html}{fragment}"),
    };
    fs::write(&path, patched).expect("the mutated artboard is written");
    path
}

// --- system.md -------------------------------------------------------------

/// The cells of a markdown table row, without the leading and trailing pipes.
fn table_cells(line: &str) -> Vec<String> {
    let body = line.trim().strip_prefix('|').unwrap_or(line.trim());
    let body = body.strip_suffix('|').unwrap_or(body);
    body.split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// `|---|:--:|` and friends.
fn is_separator(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells
            .iter()
            .all(|cell| !cell.is_empty() && cell.chars().all(|c| c == '-' || c == ':'))
}

/// The text inside the first `` `code span` `` of a cell.
fn code_span(cell: &str) -> Option<String> {
    let rest = cell.trim().strip_prefix('`')?;
    let end = rest.find('`')?;
    Some(rest[..end].to_string())
}

/// Every `**bold**` name on a line.
fn bold_names(line: &str) -> Vec<String> {
    line.split("**")
        .skip(1)
        .step_by(2)
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

/// A colour-token row: `` | `--name` | `value` | … ``.
fn token_row(line: &str) -> Option<(String, String)> {
    let cells = table_cells(line);
    let name = code_span(cells.first()?)?;
    let value = code_span(cells.get(1)?)?;
    Some((name, value))
}

fn looks_like_colour(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    lower.starts_with('#')
        || lower.starts_with("rgb(")
        || lower.starts_with("rgba(")
        || lower.starts_with("hsl(")
        || lower.starts_with("hsla(")
}

/// Compare colours by value, not by spelling: `#FFF` and `#ffffff` are one
/// token, and `0.14` and `.14` are one alpha.
fn normalise_colour(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut space = false;
    for character in value.trim().chars() {
        if character.is_whitespace() {
            if !space && !out.is_empty() {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(character.to_ascii_lowercase());
            space = false;
        }
    }
    let out = out
        .replace(",0.", ",.")
        .replace("(0.", "(.")
        .replace("/0.", "/.")
        .replace(" 0.", " .");
    match out.strip_prefix('#') {
        Some(digits) if digits.len() == 3 || digits.len() == 4 => {
            let mut expanded = String::from("#");
            for digit in digits.chars() {
                expanded.push(digit);
                expanded.push(digit);
            }
            expanded
        }
        _ => out,
    }
}

// --- HTML ------------------------------------------------------------------

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'-' || byte == b':' || byte == b'_'
}

/// Byte offset just past `needle`, or the end of the document.
fn after(html: &str, from: usize, needle: &str) -> usize {
    match html[from.min(html.len())..].find(needle) {
        Some(position) => from + position + needle.len(),
        None => html.len(),
    }
}

/// The elements of a document, with their ancestors, in source order.
fn elements(html: &str) -> Vec<Element> {
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let rest = &html[index..];
        if rest.starts_with("<!--") {
            index = after(html, index + 4, "-->");
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            index = after(html, index, ">");
            continue;
        }
        let mut cursor = index + 1;
        let closing = bytes.get(cursor) == Some(&b'/');
        if closing {
            cursor += 1;
        }
        let name_start = cursor;
        while cursor < bytes.len() && is_name_byte(bytes[cursor]) {
            cursor += 1;
        }
        if cursor == name_start {
            index += 1;
            continue;
        }
        let name = html[name_start..cursor].to_ascii_lowercase();
        // Find the closing '>' without being fooled by a quoted attribute.
        let mut end = cursor;
        let mut quote: Option<u8> = None;
        while end < bytes.len() {
            let byte = bytes[end];
            match quote {
                Some(open) if byte == open => quote = None,
                Some(_) => {}
                None if byte == b'"' || byte == b'\'' => quote = Some(byte),
                None if byte == b'>' => break,
                None => {}
            }
            end += 1;
        }
        let end = end.min(bytes.len());
        if closing {
            if let Some(position) = stack.iter().rposition(|open| open == &name) {
                stack.truncate(position);
            }
            index = (end + 1).min(bytes.len());
            continue;
        }
        let attributes = attributes(&html[cursor..end], cursor);
        let self_closing = html[cursor..end].trim_end().ends_with('/');
        out.push(Element {
            name: name.clone(),
            attrs: attributes,
            offset: index,
            ancestors: stack.clone(),
        });
        if !self_closing && !VOID_ELEMENTS.contains(&name.as_str()) {
            stack.push(name);
        }
        index = (end + 1).min(bytes.len());
    }
    out
}

fn attributes(text: &str, base: usize) -> Vec<Attribute> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b'/') {
            index += 1;
        }
        let name_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
            && bytes[index] != b'>'
            && bytes[index] != b'/'
        {
            index += 1;
        }
        if index == name_start {
            index += 1;
            continue;
        }
        let name = text[name_start..index].to_ascii_lowercase();
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if bytes.get(index) != Some(&b'=') {
            out.push(Attribute {
                name,
                value: String::new(),
                offset: base + index,
            });
            continue;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        match bytes.get(index) {
            Some(&quote) if quote == b'"' || quote == b'\'' => {
                index += 1;
                let value_start = index;
                while index < bytes.len() && bytes[index] != quote {
                    index += 1;
                }
                out.push(Attribute {
                    name,
                    value: text[value_start..index].to_string(),
                    offset: base + value_start,
                });
                index = (index + 1).min(bytes.len());
            }
            _ => {
                let value_start = index;
                while index < bytes.len()
                    && !bytes[index].is_ascii_whitespace()
                    && bytes[index] != b'>'
                {
                    index += 1;
                }
                out.push(Attribute {
                    name,
                    value: text[value_start..index].to_string(),
                    offset: base + value_start,
                });
            }
        }
    }
    out
}

/// Every quoted value of `name` used as an attribute, so a `style` inside a
/// `<script>` string is checked like a static one.
fn attribute_regions<'a>(html: &'a str, name: &str, what: &'static str) -> Vec<Region<'a>> {
    let needle = format!("{name}=");
    let bytes = html.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(position) = html[from..].find(&needle) {
        let at = from + position;
        let boundary = html[..at]
            .chars()
            .next_back()
            .is_none_or(|character| character.is_whitespace() || character == '<');
        let mut index = at + needle.len();
        if let Some(&quote) = bytes
            .get(index)
            .filter(|byte| **byte == b'"' || **byte == b'\'')
        {
            index += 1;
            let start = index;
            while index < bytes.len() && bytes[index] != quote {
                index += 1;
            }
            if boundary && start < index {
                out.push(Region {
                    text: &html[start..index],
                    base: start,
                    what,
                });
            }
        }
        from = at + needle.len();
    }
    out
}

/// The `<style>` blocks and `style` attributes of a document.
fn style_regions(html: &str) -> Vec<Region<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(position) = html[from..].find("<style") {
        let open = from + position;
        let body = after(html, open, ">");
        let end = html[body.min(html.len())..]
            .find("</style>")
            .map_or(html.len(), |at| body + at);
        if body < end {
            out.push(Region {
                text: &html[body..end],
                base: body,
                what: "a <style> block",
            });
        }
        from = end.saturating_add("</style>".len()).min(html.len());
        if from <= open {
            break;
        }
    }
    out.extend(attribute_regions(html, "style", "a style attribute"));
    out
}

/// CSS declarations of a region as `(property, value, value offset)`.
fn declarations(text: &str, base: usize) -> Vec<(String, String, usize)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index <= bytes.len() {
        let at_end = index == bytes.len();
        let byte = if at_end { b';' } else { bytes[index] };
        if byte == b';' || byte == b'}' || at_end {
            let chunk = &text[start..index];
            let (body, body_offset) = match chunk.rfind('{') {
                Some(position) => (&chunk[position + 1..], start + position + 1),
                None => (chunk, start),
            };
            if let Some(colon) = body.find(':') {
                let property = &body[..colon];
                if !property.is_empty()
                    && property
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    let raw = &body[colon + 1..];
                    let value = raw.trim_start();
                    let offset = body_offset + colon + 1 + (raw.len() - value.len());
                    out.push((
                        property.to_ascii_lowercase(),
                        value.trim_end().to_string(),
                        base + offset,
                    ));
                }
            }
            start = (index + 1).min(text.len());
        }
        index += 1;
    }
    out
}

// --- colours ---------------------------------------------------------------

fn starts_with_ignore_case(bytes: &[u8], at: usize, pattern: &[u8]) -> bool {
    bytes.len() >= at + pattern.len()
        && bytes[at..at + pattern.len()]
            .iter()
            .zip(pattern)
            .all(|(byte, expected)| byte.eq_ignore_ascii_case(expected))
}

fn find_bytes(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || from >= bytes.len() {
        return None;
    }
    (from..=bytes.len().saturating_sub(needle.len()))
        .find(|&at| bytes[at..at + needle.len()] == *needle)
}

/// Blank out CSS comments and `url(data:…)` payloads (the embedded woff2 faces)
/// while keeping every byte offset valid.
fn blank_out_css(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut index = 0;
    while index < bytes.len() {
        if starts_with_ignore_case(bytes, index, b"/*") {
            let end = find_bytes(bytes, index + 2, b"*/").map_or(bytes.len(), |at| at + 2);
            out[index..end].fill(b' ');
            index = end;
        } else if starts_with_ignore_case(bytes, index, b"url(") {
            let end = find_bytes(bytes, index, b")").map_or(bytes.len(), |at| at + 1);
            out[index..end].fill(b' ');
            index = end;
        } else {
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(byte, b'-' | b'_' | b'.' | b'&' | b'\\' | b'@' | b'#' | b'%')
}

/// Every colour literal of a CSS region as `(normalised value, offset)`.
fn colour_literals(text: &str) -> Vec<(String, usize)> {
    let blank = blank_out_css(text);
    let bytes = blank.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'#' {
            let mut end = index + 1;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            let digits = end - index - 1;
            let boundary = index == 0 || !is_ident_byte(bytes[index - 1]);
            if boundary && matches!(digits, 3 | 4 | 6 | 8) {
                out.push((normalise_colour(&text[index..end]), index));
                index = end;
                continue;
            }
        } else if bytes[index].is_ascii_alphabetic() {
            let mut end = index;
            while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                end += 1;
            }
            let function = blank[index..end].to_ascii_lowercase();
            let boundary = index == 0 || !is_ident_byte(bytes[index - 1]);
            if boundary
                && matches!(function.as_str(), "rgb" | "rgba" | "hsl" | "hsla")
                && bytes.get(end) == Some(&b'(')
                && let Some(close) = blank[end..].find(')')
            {
                let literal_end = end + close + 1;
                out.push((normalise_colour(&text[index..literal_end]), index));
                index = literal_end;
                continue;
            }
            index = end.max(index + 1);
            continue;
        }
        index += 1;
    }
    out
}

// --- faces -----------------------------------------------------------------

fn var_name(part: &str) -> Option<String> {
    let inner = part.strip_prefix("var(")?.strip_suffix(')')?.trim();
    let name = inner.split(',').next().unwrap_or(inner).trim();
    name.strip_prefix("--").map(str::to_string)
}

/// The family part of a `font` shorthand: everything after the size token.
fn shorthand_families(value: &str) -> Option<String> {
    let mut size_seen = false;
    let mut families = Vec::new();
    for token in value.split_whitespace() {
        if size_seen {
            families.push(token);
            continue;
        }
        if token.contains("px")
            || token.contains('%')
            || token.ends_with("pt")
            || token.ends_with("em")
            || token.ends_with("rem")
        {
            size_seen = true;
        }
    }
    if size_seen && !families.is_empty() {
        Some(families.join(" "))
    } else {
        None
    }
}

// --- report ----------------------------------------------------------------

fn line_of(html: &str, offset: usize) -> usize {
    1 + html.as_bytes()[..offset.min(html.len())]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
}

fn display(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}
