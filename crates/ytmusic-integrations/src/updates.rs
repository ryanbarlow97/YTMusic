//! Safe, read-only GitHub Releases update checker. `install` puts a release in place.
//!
//! Queries GitHub's latest release endpoint with a strict timeout, compares
//! semantic versions cleanly, validates release links, and strips raw HTML from
//! release notes so native UI text/markdown rendering has zero HTML/XSS exposure.

use reqwest::StatusCode;
use reqwest::header::{ACCEPT, USER_AGENT};
use serde::Deserialize;
use std::cmp::Ordering;
use std::time::Duration;
use ytmusic_core::{UpdateInfo, UpdatePackage};

/// GitHub Releases API endpoint for checking the latest published YTMusic release.
pub const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/ryanbarlow97/YTMusic/releases/latest";

/// Fallback web URL used if a release payload omits or provides an invalid `html_url`.
const FALLBACK_RELEASE_PAGE_URL: &str = "https://github.com/ryanbarlow97/YTMusic/releases/latest";

/// Where the files of every release are.
const DOWNLOADS: &str = "https://github.com/ryanbarlow97/YTMusic/releases/download/";

/// Request timeout enforced on update checks so startup never hangs.
const UPDATE_CHECK_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

/// What a release has for this system, as long as it comes from this project.
fn package_of(assets: &[GitHubAsset]) -> Option<UpdatePackage> {
    let address = |name: &str| {
        let asset = assets.iter().find(|asset| asset.name == name)?;
        let address = &asset.browser_download_url;
        address.starts_with(DOWNLOADS).then(|| address.clone())
    };
    let name = crate::install::PACKAGE?;
    Some(UpdatePackage {
        name: name.to_owned(),
        url: address(name)?,
        sums_url: address("SHA256SUMS.txt")?,
    })
}

/// Checks GitHub Releases for a version newer than `current_version`.
///
/// - Sends `User-Agent: YTMusic/{current_version}` and enforces an 8-second timeout.
/// - Treats HTTP 404 (no releases published yet) as `Ok(None)`.
/// - Returns `Ok(Some(UpdateInfo))` only when the published release tag is strictly
///   newer than `current_version` according to [`is_newer_version`].
/// - Strips all HTML from release notes and enforces an `https://` release URL.
pub async fn check_for_updates(
    client: &reqwest::Client,
    current_version: &str,
) -> Result<Option<UpdateInfo>, String> {
    check_for_updates_from_url(client, current_version, LATEST_RELEASE_URL).await
}

async fn check_for_updates_from_url(
    client: &reqwest::Client,
    current_version: &str,
    endpoint_url: &str,
) -> Result<Option<UpdateInfo>, String> {
    let ua_version = sanitize_user_agent_version(current_version);
    let user_agent = format!("YTMusic/{ua_version}");

    let response = client
        .get(endpoint_url)
        .header(USER_AGENT, user_agent)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(UPDATE_CHECK_TIMEOUT)
        .send()
        .await
        .map_err(|err| format!("failed to check for updates: {err}"))?;

    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        tracing::debug!("no published GitHub release found (HTTP 404)");
        return Ok(None);
    }
    if !status.is_success() {
        return Err(format!(
            "GitHub releases check failed with HTTP {}",
            status.as_u16()
        ));
    }

    let release: GitHubRelease = response
        .json()
        .await
        .map_err(|err| format!("failed to parse GitHub release response: {err}"))?;

    if release.draft {
        return Ok(None);
    }

    if !is_newer_version(current_version, &release.tag_name) {
        return Ok(None);
    }

    let version = normalize_version_display(&release.tag_name);
    let name = release
        .name
        .as_deref()
        .map(strip_html)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("YTMusic {version}"));
    let notes = release.body.as_deref().map(strip_html).unwrap_or_default();
    let url = sanitize_release_url(release.html_url.as_deref());

    Ok(Some(UpdateInfo {
        version,
        name,
        notes,
        url,
        package: package_of(&release.assets),
    }))
}

/// Returns `true` if `latest` represents a strictly newer semantic version than `current`.
///
/// Handles optional leading `v`/`V` prefixes, 1- to 3-segment numeric cores
/// (`major[.minor[.patch]]`), SemVer 2.0.0 pre-release precedence (e.g.
/// `1.0.0-alpha.1 < 1.0.0-beta.2 < 1.0.0-beta.10 < 1.0.0`), and ignores `+build`
/// metadata. Returns `false` if either input cannot be parsed.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    let (Some(cur), Some(lat)) = (SemVer::parse(current), SemVer::parse(latest)) else {
        return false;
    };
    lat > cur
}

/// Strips raw HTML tags, comments, and active elements (`<script>`, `<style>`,
/// `<svg>`, `<iframe>`, `<object>`) from `input` while preserving readable plain
/// text and standard Markdown.
pub fn strip_html(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut current = normalized;

    // Iterate to a fixed point (bounded) to neutralize nested obfuscated tags
    // such as `<scr<script>ipt>...</script>`.
    for _ in 0..8 {
        let next = strip_html_once(&current);
        if next == current {
            break;
        }
        current = next;
    }

    let decoded = decode_safe_entities(&current);
    clean_whitespace(&decoded)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemVer<'a> {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<&'a str>,
}

impl<'a> SemVer<'a> {
    fn parse(raw: &'a str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        if without_v.is_empty() {
            return None;
        }

        // Ignore build metadata (`+...`) before splitting `-prerelease`.
        let without_build = without_v
            .split_once('+')
            .map_or(without_v, |(head, _)| head);
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parse_u64_strict(parts.next()?)?;
        let minor = match parts.next() {
            Some(s) => parse_u64_strict(s)?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(s) => parse_u64_strict(s)?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }

        let prerelease = match pre {
            None => Vec::new(),
            Some(pre_str) => {
                if pre_str.is_empty() {
                    return None;
                }
                let mut ids = Vec::new();
                for id in pre_str.split('.') {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        return None;
                    }
                    ids.push(id);
                }
                ids
            }
        };

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for SemVer<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_prerelease(&self.prerelease, &other.prerelease))
    }
}

impl PartialOrd for SemVer<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_u64_strict(segment: &str) -> Option<u64> {
    if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    segment.parse::<u64>().ok()
}

fn compare_prerelease(a: &[&str], b: &[&str]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater, // stable > prerelease
        (false, true) => Ordering::Less,    // prerelease < stable
        (false, false) => {
            for (lhs, rhs) in a.iter().zip(b.iter()) {
                let ord = compare_prerelease_ident(lhs, rhs);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            a.len().cmp(&b.len())
        }
    }
}

fn compare_prerelease_ident(a: &str, b: &str) -> Ordering {
    let a_num = a.bytes().all(|c| c.is_ascii_digit());
    let b_num = b.bytes().all(|c| c.is_ascii_digit());
    match (a_num, b_num) {
        (true, true) => {
            let a_trimmed = a.trim_start_matches('0');
            let b_trimmed = b.trim_start_matches('0');
            a_trimmed
                .len()
                .cmp(&b_trimmed.len())
                .then_with(|| a_trimmed.cmp(b_trimmed))
        }
        (true, false) => Ordering::Less, // numeric < alphanumeric (SemVer 2.0.0 §11.4.3)
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}

fn sanitize_user_agent_version(version: &str) -> String {
    let cleaned: String = version
        .trim()
        .trim_start_matches(['v', 'V'])
        .chars()
        .filter(|c| c.is_ascii_graphic() && !matches!(c, '(' | ')' | '/'))
        .collect();
    if cleaned.is_empty() {
        "0.0.0".to_string()
    } else {
        cleaned
    }
}

fn normalize_version_display(tag: &str) -> String {
    let trimmed = tag.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if stripped.is_empty() {
        trimmed.to_string()
    } else {
        stripped.to_string()
    }
}

fn sanitize_release_url(candidate: Option<&str>) -> String {
    if let Some(raw) = candidate.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(parsed) = url::Url::parse(raw)
        && parsed.scheme() == "https"
        && parsed.host_str().is_some()
    {
        return parsed.into();
    }
    FALLBACK_RELEASE_PAGE_URL.to_string()
}

fn strip_html_once(input: &str) -> String {
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0;

    while i < len {
        if bytes[i] != b'<' {
            let next_lt = bytes[i..]
                .iter()
                .position(|&b| b == b'<')
                .map_or(len, |offset| i + offset);
            out.push_str(&input[i..next_lt]);
            i = next_lt;
            continue;
        }

        // HTML comment: <!-- ... -->
        if input[i..].starts_with("<!--") {
            if let Some(end_offset) = input[i + 4..].find("-->") {
                i = i + 4 + end_offset + 3;
            } else {
                break;
            }
            continue;
        }

        // CDATA section: <![CDATA[ ... ]]>
        if input[i..].starts_with("<![CDATA[") {
            if let Some(end_offset) = input[i + 9..].find("]]>") {
                i = i + 9 + end_offset + 3;
            } else {
                break;
            }
            continue;
        }

        if !looks_like_tag_start(bytes, i) {
            out.push('<');
            i += 1;
            continue;
        }

        // Scan until the closing `>` (respecting quoted attributes).
        match find_tag_end(bytes, i) {
            None => {
                // Fail closed on unclosed tags so raw `<tag ...` never leaks.
                break;
            }
            Some(end_gt) => {
                let tag_inner = &input[i + 1..end_gt];
                let (is_closing, tag_name) = parse_tag_name(tag_inner);
                let is_self_closing = tag_inner.trim_end().ends_with('/');
                i = end_gt + 1;

                if !is_closing && !is_self_closing && is_stripped_block_element(&tag_name) {
                    i = skip_until_closing_tag(input, i, &tag_name);
                } else if emits_newline_for_tag(is_closing, &tag_name)
                    && bytes.get(i) != Some(&b'\n')
                {
                    push_newline_if_needed(&mut out);
                }
            }
        }
    }

    out
}

fn looks_like_tag_start(bytes: &[u8], lt_pos: usize) -> bool {
    let Some(&next) = bytes.get(lt_pos + 1) else {
        return false;
    };
    if next.is_ascii_alphabetic() || next == b'!' || next == b'?' {
        return true;
    }
    if next == b'/' {
        return bytes.get(lt_pos + 2).is_some_and(u8::is_ascii_alphabetic);
    }
    false
}

fn find_tag_end(bytes: &[u8], lt_pos: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    let mut pos = lt_pos + 1;

    while pos < bytes.len() {
        let b = bytes[pos];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(pos),
                _ => {}
            },
        }
        pos += 1;
    }

    None
}

fn parse_tag_name(inner: &str) -> (bool, String) {
    let trimmed = inner.trim_start();
    let (is_closing, rest) = match trimmed.strip_prefix('/') {
        Some(r) => (true, r.trim_start()),
        None => (false, trimmed),
    };
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    (is_closing, name)
}

fn is_stripped_block_element(tag_name: &str) -> bool {
    matches!(tag_name, "script" | "style" | "svg" | "iframe" | "object")
}

fn skip_until_closing_tag(input: &str, start: usize, tag_name: &str) -> usize {
    let bytes = input.as_bytes();
    let name_bytes = tag_name.as_bytes();
    let allow_nesting = !matches!(tag_name, "script" | "style");
    let mut depth: usize = 1;
    let mut i = start;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }

        if let Some(after_close) = match_closing_tag_at(bytes, i, name_bytes) {
            depth -= 1;
            i = after_close;
            if depth == 0 {
                return i;
            }
            continue;
        }

        if allow_nesting && let Some(after_open) = match_opening_tag_at(bytes, i, name_bytes) {
            depth += 1;
            i = after_open;
            continue;
        }

        i += 1;
    }

    bytes.len()
}

fn match_closing_tag_at(bytes: &[u8], pos: usize, tag_name: &[u8]) -> Option<usize> {
    if bytes.get(pos) != Some(&b'<') || bytes.get(pos + 1) != Some(&b'/') {
        return None;
    }
    let mut cursor = pos + 2;
    while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
        cursor += 1;
    }
    let end_name = cursor + tag_name.len();
    let slice = bytes.get(cursor..end_name)?;
    if !slice.eq_ignore_ascii_case(tag_name) {
        return None;
    }
    let boundary = *bytes.get(end_name)?;
    if !boundary.is_ascii_whitespace() && boundary != b'>' {
        return None;
    }
    let mut gt = end_name;
    while gt < bytes.len() && bytes[gt] != b'>' {
        gt += 1;
    }
    (gt < bytes.len()).then_some(gt + 1)
}

fn match_opening_tag_at(bytes: &[u8], pos: usize, tag_name: &[u8]) -> Option<usize> {
    if bytes.get(pos) != Some(&b'<') {
        return None;
    }
    let start_name = pos + 1;
    let end_name = start_name + tag_name.len();
    let slice = bytes.get(start_name..end_name)?;
    if !slice.eq_ignore_ascii_case(tag_name) {
        return None;
    }
    let boundary = *bytes.get(end_name)?;
    if !boundary.is_ascii_whitespace() && boundary != b'>' && boundary != b'/' {
        return None;
    }
    let end_gt = find_tag_end(bytes, pos)?;
    let self_closing = bytes[pos + 1..end_gt]
        .iter()
        .rev()
        .find(|b| !b.is_ascii_whitespace())
        == Some(&b'/');
    (!self_closing).then_some(end_gt + 1)
}

fn emits_newline_for_tag(is_closing: bool, tag_name: &str) -> bool {
    if matches!(tag_name, "br" | "hr") {
        return true;
    }
    is_closing
        && matches!(
            tag_name,
            "p" | "div"
                | "li"
                | "summary"
                | "details"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "tr"
                | "blockquote"
                | "pre"
        )
}

fn push_newline_if_needed(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Decodes only harmless typographic entities without ever synthesizing `<` or `>`.
fn decode_safe_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

fn clean_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut consecutive_blank = 0usize;

    for raw_line in input.lines() {
        let line = raw_line.trim_end();
        if line.is_empty() {
            if !out.is_empty() && consecutive_blank == 0 {
                out.push('\n');
                consecutive_blank += 1;
            }
        } else {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(line);
            consecutive_blank = 0;
        }
    }

    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn semver_major_minor_patch_and_prefix() {
        assert!(is_newer_version("0.1.0", "1.0.0"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.1.9", "0.1.10"));
        assert!(is_newer_version("0.9.9", "0.10.0"));
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("v0.1.0", "0.2.0"));
        assert!(is_newer_version("V1.2", "v1.2.1"));
    }

    #[test]
    fn semver_equal_and_downgrade() {
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "V0.1.0"));
        assert!(!is_newer_version("1.2.3+build.1", "1.2.3+build.2"));
        assert!(!is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.1.10", "0.1.9"));
        assert!(!is_newer_version("0.1.0", "invalid"));
        assert!(!is_newer_version("invalid", "0.2.0"));
    }

    #[test]
    fn semver_prerelease_precedence() {
        assert!(is_newer_version("1.0.0-beta.1", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0-beta.1"));
        assert!(is_newer_version("1.0.0-alpha.1", "1.0.0-beta.1"));
        assert!(is_newer_version("1.0.0-beta.2", "1.0.0-beta.10"));
        assert!(!is_newer_version("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(is_newer_version("1.0.0-alpha", "1.0.0-alpha.1"));
        assert!(is_newer_version("1.0.0-1", "1.0.0-alpha"));
        assert!(!is_newer_version("1.0.0-rc.1", "1.0.0-rc.1"));
        assert!(is_newer_version("0.9.0", "1.0.0-beta.1"));
    }

    #[test]
    fn strip_html_removes_tags_comments_and_active_content() {
        assert_eq!(
            strip_html("<b>Bold</b> and <i>italic</i>"),
            "Bold and italic"
        );
        assert_eq!(
            strip_html("Line 1<br>Line 2<br />Line 3"),
            "Line 1\nLine 2\nLine 3"
        );
        assert_eq!(
            strip_html("<p>Intro</p><script>alert('xss')</script><p>Outro</p>"),
            "Intro\nOutro"
        );
        assert_eq!(
            strip_html("<style>body { color: red; }</style>Visible text"),
            "Visible text"
        );
        assert_eq!(
            strip_html("<svg onload=\"alert(1)\"><path d=\"M0 0\"/></svg>Clean"),
            "Clean"
        );
        assert_eq!(
            strip_html("Before<!-- hidden > comment --> After"),
            "Before After"
        );
        assert_eq!(
            strip_html(
                "<img src=x onerror=\"alert(1)\">Safe <a href=\"javascript:alert(1)\" title=\"1 > 0\">link</a>"
            ),
            "Safe link"
        );
        assert_eq!(strip_html("<<b/>img src=x onerror=alert(1)>Safe"), "Safe");
        let nested = strip_html("<scr<script>ipt>alert(1)</script>Safe");
        assert!(!nested.contains('<'));
        assert!(nested.ends_with("Safe"));
        assert_eq!(
            strip_html("<SCRIPT>if (a < b && c > d) { alert(1); }</SCRIPT>Clean"),
            "Clean"
        );
        assert_eq!(
            strip_html("<iframe src=\"https://evil.example\">fallback</iframe>OK"),
            "OK"
        );
        assert_eq!(strip_html("Trailing <img src=x"), "Trailing");
    }

    #[test]
    fn strip_html_preserves_markdown_and_comparisons() {
        let notes = "## What's New\n- Latency < 10ms &amp; cleaner audio\n- Improved EQ\n";
        assert_eq!(
            strip_html(notes),
            "## What's New\n- Latency < 10ms & cleaner audio\n- Improved EQ"
        );

        let details = "<details><summary>Changelog</summary>\n- Item A\n- Item B\n</details>";
        assert_eq!(strip_html(details), "Changelog\n- Item A\n- Item B");
    }

    async fn spawn_mock_server(
        status_line: &'static str,
        body: &'static str,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let response = format!(
                "HTTP/1.1 {status_line}\r\n\
                 Content-Type: application/json\r\n\
                 Content-Length: {}\r\n\
                 Connection: close\r\n\r\n\
                 {body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            req
        });
        (format!("http://{addr}/releases/latest"), handle)
    }

    #[test]
    fn packages_come_from_this_project() {
        let Some(name) = crate::install::PACKAGE else {
            return;
        };
        let assets = |from: &str| {
            let asset = |name: &str| GitHubAsset {
                name: name.to_owned(),
                browser_download_url: format!("{from}v0.2.0/{name}"),
            };
            [asset("other"), asset("SHA256SUMS.txt"), asset(name)]
        };
        let found = package_of(&assets(DOWNLOADS)).expect("a package");
        assert_eq!(found.url, format!("{DOWNLOADS}v0.2.0/{name}"));
        assert_eq!(package_of(&assets("https://example.com/")), None);
        assert_eq!(package_of(&assets(DOWNLOADS)[..2]), None);
    }

    #[tokio::test]
    async fn check_for_updates_handles_404_as_none() {
        let (url, server) = spawn_mock_server("404 Not Found", r#"{"message":"Not Found"}"#).await;
        let client = reqwest::Client::new();
        let res = check_for_updates_from_url(&client, "0.1.0", &url).await;
        assert_eq!(res, Ok(None));
        let req = server.await.unwrap();
        assert!(
            req.to_ascii_lowercase()
                .contains("user-agent: ytmusic/0.1.0")
        );
    }

    #[tokio::test]
    async fn check_for_updates_returns_sanitized_update_when_newer() {
        let body = r###"{
            "tag_name": "v0.2.0",
            "name": "<b>YTMusic 0.2.0</b>",
            "body": "## Changes\n<script>alert(1)</script>- Faster startup<br>Fixed bug",
            "html_url": "https://github.com/ryanbarlow97/YTMusic/releases/tag/v0.2.0",
            "draft": false
        }"###;
        let (url, server) = spawn_mock_server("200 OK", body).await;
        let client = reqwest::Client::new();
        let res = check_for_updates_from_url(&client, "0.1.0", &url)
            .await
            .unwrap();
        assert_eq!(
            res,
            Some(UpdateInfo {
                version: "0.2.0".to_string(),
                name: "YTMusic 0.2.0".to_string(),
                notes: "## Changes\n- Faster startup\nFixed bug".to_string(),
                url: "https://github.com/ryanbarlow97/YTMusic/releases/tag/v0.2.0".to_string(),
                package: None,
            })
        );
        let _ = server.await.unwrap();
    }

    #[tokio::test]
    async fn check_for_updates_returns_none_when_up_to_date_and_sanitizes_bad_url() {
        let same_body = r#"{
            "tag_name": "v0.1.0",
            "name": "YTMusic 0.1.0",
            "body": "Initial release",
            "html_url": "https://github.com/ryanbarlow97/YTMusic/releases/tag/v0.1.0"
        }"#;
        let (url, server) = spawn_mock_server("200 OK", same_body).await;
        let client = reqwest::Client::new();
        let res = check_for_updates_from_url(&client, "0.1.0", &url)
            .await
            .unwrap();
        assert_eq!(res, None);
        let _ = server.await.unwrap();

        let unsafe_url_body = r#"{
            "tag_name": "v0.3.0",
            "name": "",
            "body": "Release notes",
            "html_url": "javascript:alert(1)"
        }"#;
        let (url2, server2) = spawn_mock_server("200 OK", unsafe_url_body).await;
        let info = check_for_updates_from_url(&client, "0.1.0", &url2)
            .await
            .unwrap()
            .expect("expected update info");
        assert_eq!(info.name, "YTMusic 0.3.0");
        assert_eq!(info.url, FALLBACK_RELEASE_PAGE_URL);
        let _ = server2.await.unwrap();
    }
}
