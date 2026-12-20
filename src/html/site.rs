//! Opaque browser origins map only to one captured project directory. URL
//! normalization and canonical host replies both enforce this boundary.
use super::*;
use base64::Engine as _;
use std::io::Read;

pub(crate) struct Site {
    pub source: Arc<str>,
    pub root: PathBuf,
    pub path: PathBuf,
    pub origin: String,
}
impl Site {
    pub fn new(source: String, path: &str, project: Option<&str>) -> Result<Self> {
        let path = PathBuf::from(path);
        ensure!(
            path.is_absolute(),
            "Save the HTML file before previewing it"
        );
        ensure!(path.file_name().is_some(), "HTML preview needs a file path");
        let root = project
            .map(PathBuf::from)
            .filter(|root| path.starts_with(root))
            // Explicitly opening an HTML document in a hidden output directory
            // admits its ordinary sibling assets, with that narrower boundary.
            .filter(|root| {
                path.parent()
                    .unwrap()
                    .strip_prefix(root)
                    .is_ok_and(|relative| {
                        !relative
                            .components()
                            .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
                    })
            })
            .unwrap_or_else(|| path.parent().unwrap().to_path_buf());
        let mut token = [0; 24];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut token)?;
        let name = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(token)
            .to_ascii_lowercase();
        Ok(Self {
            source: source.into(),
            root,
            path,
            origin: format!("https://{name}.rode-preview.invalid"),
        })
    }
    pub fn url(&self) -> Result<String> {
        let mut url = url::Url::parse(&self.origin)?;
        let relative = self.path.strip_prefix(&self.root)?;
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("Invalid HTML origin"))?
            .extend(
                relative
                    .components()
                    .map(|p| p.as_os_str().to_string_lossy()),
            );
        Ok(url.into())
    }
    pub fn resolve(&self, raw: &str) -> Result<PathBuf> {
        let url = url::Url::parse(raw)?;
        ensure!(
            url.origin().ascii_serialization() == self.origin,
            "External HTML resource"
        );
        let decoded = percent_encoding::percent_decode_str(url.path()).decode_utf8()?;
        let mut path = self.root.clone();
        let mut hidden = false;
        for part in decoded.split('/').filter(|p| !p.is_empty()) {
            ensure!(
                !matches!(part, "." | "..")
                    && !part.contains(['\\', '\0'])
                    && !part.chars().any(char::is_control),
                "Hidden files and path traversal are unavailable in HTML previews"
            );
            hidden |= part.starts_with('.');
            path.push(part);
        }
        // The user explicitly opened this source; hidden siblings remain
        // unavailable to scripts, stylesheets and other resource requests.
        ensure!(
            !hidden || path == self.path,
            "Hidden resources are unavailable in HTML previews"
        );
        ensure!(
            path.starts_with(&self.root),
            "HTML resource escaped its document root"
        );
        Ok(path)
    }
    /// Recheck the host's canonical reply: a visible symlink must not bypass
    /// either the preview root or the hidden-resource rule.
    pub fn validate_asset(root: &Path, path: &Path) -> Result<()> {
        let relative = path
            .strip_prefix(root)
            .context("HTML asset symlink escaped the preview root")?;
        ensure!(
            !relative
                .components()
                .any(|part| part.as_os_str().to_string_lossy().starts_with('.')),
            "HTML asset symlink points to a hidden resource"
        );
        Ok(())
    }
    pub fn resource(&self, raw: &str, read: &ReadAsset) -> Result<Vec<u8>> {
        let path = self.resolve(raw)?;
        if path == self.path {
            return Ok(self.source.as_bytes().to_vec());
        }
        read(path.to_str().context("HTML resource path must be UTF-8")?)
    }
}
pub(super) fn mime(path: &str) -> &'static str {
    match Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "xhtml" => "application/xhtml+xml; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "txt" | "csv" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}
