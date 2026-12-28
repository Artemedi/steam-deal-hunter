//! Build script that embeds all compiled Svelte 5 UI files from `ui_dist/`
//! directly into the compiled binary as static byte slices.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn content_type_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        _ => "application/octet-stream",
    }
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    items.sort();
    for path in items {
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                let url_rel = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((url_rel, path));
            }
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ui_dir = env::var("SDH_UI_DIST_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("ui_dist"));
    println!("cargo:rerun-if-changed=ui_dist");
    println!("cargo:rerun-if-env-changed=SDH_UI_DIST_DIR");

    let mut files = Vec::new();
    collect_files(&ui_dir, &ui_dir, &mut files);

    let index_html = fs::read_to_string(ui_dir.join("index.html")).unwrap_or_default();
    if !index_html.is_empty() {
        files.retain(|(rel, _)| !rel.starts_with("assets/") || index_html.contains(rel.as_str()));
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let dest = out_dir.join("embedded_ui.rs");

    let mut code = String::from(
        "/// Embedded static frontend assets mapped from `/static/<rel>`.\n\
         pub static EMBEDDED_ASSETS: &[(&str, &str, &[u8])] = &[\n",
    );
    for (rel, full_path) in files {
        println!("cargo:rerun-if-changed={}", full_path.display());
        let route = format!("/static/{rel}");
        let mime = content_type_for(&full_path);
        let abs = full_path.canonicalize().unwrap_or(full_path);
        let abs_str = abs.to_string_lossy();
        // Strip Windows extended-length prefix if present to keep include_bytes! happy.
        let clean = abs_str.strip_prefix(r"\\?\").unwrap_or(&abs_str);
        code.push_str(&format!(
            "    ({route:?}, {mime:?}, include_bytes!({clean:?})),\n"
        ));
    }
    code.push_str("];\n");
    fs::write(dest, code).expect("failed to write embedded_ui.rs");
}
