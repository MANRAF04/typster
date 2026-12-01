//! Finds and downloads a font family, which the webview then adds to the
//! project so the font travels with it and collaborators get it too. Fonts
//! come from Google Fonts, plus the TeX Gyre fonts LaTeX users expect, from CTAN.

use std::io;

use serde::{Deserialize, Serialize};
use tauri::ipc::Response;
use typst_kit::downloader::{Downloader, SystemDownloader};

const USER_AGENT: &str = concat!("typster/", env!("CARGO_PKG_VERSION"));
const CTAN: &str = "https://mirrors.ctan.org/fonts";
/// `download_font` gets its URL from the webview, so it only fetches from these.
const FONT_HOSTS: [&str; 2] = ["https://fonts.gstatic.com/", "https://mirrors.ctan.org/"];
const TEX_GYRE: [&str; 7] = ["adventor", "bonum", "cursor", "heros", "pagella", "schola", "termes"];
const TEX_GYRE_MATH: [&str; 4] = ["bonum", "pagella", "schola", "termes"];
/// Regular, bold, italic and bold italic cover what documents use.
const STYLES: [(bool, u16, &str); 4] =
    [(false, 400, "Regular"), (false, 700, "Bold"), (true, 400, "Italic"), (true, 700, "BoldItalic")];

#[derive(Serialize)]
pub struct FontFile {
    name: String,
    url: String,
}

#[derive(Deserialize)]
struct Fontsource {
    family: String,
    #[serde(rename = "type")]
    kind: String,
    weights: Vec<u16>,
    styles: Vec<String>,
}

/// The files of a family. `family` may be lowercase, as in Typst's
/// "unknown font family" warning.
#[tauri::command]
pub async fn font_files(family: String) -> Result<Vec<FontFile>, String> {
    blocking(move || {
        let family = family.trim().to_lowercase();
        tex_gyre(&family).map_or_else(|| google(&family), Ok)
    })
    .await
}

#[tauri::command]
pub async fn download_font(url: String) -> Result<Response, String> {
    if !FONT_HOSTS.iter().any(|host| url.starts_with(host)) {
        return Err(format!("Fonts aren't downloaded from {url}."));
    }
    blocking(move || get(&url).map(Response::new).map_err(|e| format!("Couldn't download {url}: {e}"))).await
}

/// Downloads block, so they run off the async runtime's worker threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn tex_gyre(family: &str) -> Option<Vec<FontFile>> {
    let name = family.strip_prefix("tex gyre ")?;
    let ctan = |dir: &str, file: String| FontFile { url: format!("{CTAN}/{dir}/opentype/{file}"), name: file };
    if let Some(name) = name.strip_suffix(" math") {
        return TEX_GYRE_MATH.contains(&name).then(|| vec![ctan("tex-gyre-math", format!("texgyre{name}-math.otf"))]);
    }
    TEX_GYRE.contains(&name).then(|| {
        ["regular", "bold", "italic", "bolditalic"].map(|style| ctan("tex-gyre", format!("texgyre{name}-{style}.otf"))).into()
    })
}

/// Fontsource knows the family's real capitalization and styles, which the
/// Google Fonts CSS API needs. For a non-browser user agent that API links one
/// complete TTF per style, with every script included.
fn google(family: &str) -> Result<Vec<FontFile>, String> {
    let not_found = || format!("{family} isn't on Google Fonts.");
    let id = family.split_whitespace().collect::<Vec<_>>().join("-");
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(not_found());
    }
    let meta = get(&format!("https://api.fontsource.org/v1/fonts/{id}")).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => not_found(),
        _ => format!("Couldn't look up {family}: {e}"),
    })?;
    let meta: Fontsource = serde_json::from_slice(&meta).map_err(|_| not_found())?;
    if meta.kind != "google" {
        return Err(not_found());
    }
    let mut files = Vec::new();
    for (italic, weight, style) in STYLES {
        let style_name = if italic { "italic" } else { "normal" };
        if !meta.weights.contains(&weight) || !meta.styles.iter().any(|s| s == style_name) {
            continue;
        }
        let query = format!("{}:ital,wght@{},{weight}", meta.family.replace(' ', "+"), u8::from(italic));
        let css = get(&format!("https://fonts.googleapis.com/css2?family={query}"))
            .map_err(|e| format!("Couldn't look up {}: {e}", meta.family))?;
        let url = css_url(&String::from_utf8_lossy(&css)).ok_or_else(not_found)?;
        files.push(FontFile { name: format!("{}-{style}.ttf", meta.family.replace(' ', "")), url });
    }
    if files.is_empty() { Err(not_found()) } else { Ok(files) }
}

/// The first `url(...)` in a stylesheet.
fn css_url(css: &str) -> Option<String> {
    let rest = css.split_once("url(")?.1;
    Some(rest.split_once(')')?.0.to_string())
}

fn get(url: &str) -> io::Result<Vec<u8>> {
    SystemDownloader::new(USER_AGENT).download(&"font", url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_tex_gyre_to_ctan() {
        let files = tex_gyre("tex gyre pagella").unwrap();
        assert_eq!(files.len(), 4);
        assert_eq!(files[3].url, "https://mirrors.ctan.org/fonts/tex-gyre/opentype/texgyrepagella-bolditalic.otf");
        assert_eq!(tex_gyre("tex gyre pagella math").unwrap()[0].name, "texgyrepagella-math.otf");
        assert!(tex_gyre("tex gyre heros math").is_none(), "Heros has no math font");
        assert!(tex_gyre("inter").is_none());
        assert!(files.iter().all(|file| FONT_HOSTS.iter().any(|host| file.url.starts_with(host))));
    }

    #[test]
    fn finds_the_font_url_in_google_css() {
        let css = "@font-face {\n  font-family: 'Inter';\n  src: url(https://fonts.gstatic.com/s/inter/v1/x.ttf) format('truetype');\n}";
        assert_eq!(css_url(css).as_deref(), Some("https://fonts.gstatic.com/s/inter/v1/x.ttf"));
        assert_eq!(css_url("no fonts"), None);
    }
}
