use std::path::{Component, Path, PathBuf};
use url::{ParseError, Url};

/// Resolves and validates a navigation target for Chromium.
///
/// Allowed targets:
/// - `http://` and `https://` URLs
/// - `local://<path>` resolved strictly inside `local_dir`
/// - `file://` URLs or filesystem paths strictly inside `workspace_dir` or `local_dir`
///
/// Always blocks arbitrary `file://` paths outside those roots (including symlinks and `..`
/// traversal) and dangerous schemes (`chrome://`, `javascript:`, `data:`, `about:`, etc.).
pub fn resolve_navigation_url(
    raw: &str,
    workspace_dir: Option<&Path>,
    local_dir: Option<&Path>,
) -> Result<Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL must not be empty".to_owned());
    }

    if let Some(rest) = trimmed.strip_prefix("local://") {
        let Some(local_root) = local_dir else {
            return Err("local:// URLs are unavailable in this session.".to_owned());
        };
        let (path_part, query, fragment) = split_suffix(rest);
        let rel = path_part.trim_start_matches('/');
        if rel.is_empty() {
            return Err(format!("Path is a directory, not a file: '{trimmed}'"));
        }
        let rel_path = Path::new(rel);
        if rel_path.is_absolute()
            || rel_path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        {
            return Err(format!("Blocked path outside local:// directory: '{trimmed}'"));
        }
        let candidate = local_root.join(rel_path);
        return contained_file_url(&candidate, &[local_root], trimmed, query, fragment);
    }

    match Url::parse(trimmed) {
        Ok(parsed) => match parsed.scheme() {
            "http" | "https" => Ok(parsed),
            "file" => {
                let roots = collect_roots(workspace_dir, local_dir);
                if roots.is_empty() {
                    return Err(
                        "Blocked URL scheme 'file://'. Only http:// and https:// URLs are allowed."
                            .to_owned(),
                    );
                }
                let path = parsed
                    .to_file_path()
                    .map_err(|()| format!("Invalid file URL '{trimmed}'"))?;
                contained_file_url(&path, &roots, trimmed, parsed.query(), parsed.fragment())
            }
            scheme => Err(format!(
                "Blocked URL scheme '{scheme}://'. Allowed: http://, https://, local://, or files inside the workspace."
            )),
        },
        Err(ParseError::RelativeUrlWithoutBase) => {
            let roots = collect_roots(workspace_dir, local_dir);
            let (path_part, query, fragment) = split_suffix(trimmed);
            let p = Path::new(path_part);
            let candidate = if p.is_absolute() && !roots.is_empty() {
                p.to_path_buf()
            } else if let Some(ws) = workspace_dir {
                ws.join(p)
            } else {
                return Err(format!(
                    "Invalid URL '{trimmed}': relative paths require a workspace"
                ));
            };
            contained_file_url(&candidate, &roots, trimmed, query, fragment)
        }
        Err(err) => Err(format!("Invalid URL '{trimmed}': {err}")),
    }
}

fn collect_roots<'a>(
    workspace_dir: Option<&'a Path>,
    local_dir: Option<&'a Path>,
) -> Vec<&'a Path> {
    let mut roots = Vec::with_capacity(2);
    if let Some(ws) = workspace_dir {
        roots.push(ws);
    }
    if let Some(local) = local_dir {
        roots.push(local);
    }
    roots
}

fn split_suffix(raw: &str) -> (&str, Option<&str>, Option<&str>) {
    let (before_frag, fragment) = match raw.split_once('#') {
        Some((head, frag)) => (head, Some(frag)),
        None => (raw, None),
    };
    let (path, query) = match before_frag.split_once('?') {
        Some((head, q)) => (head, Some(q)),
        None => (before_frag, None),
    };
    (path, query, fragment)
}

fn contained_file_url(
    candidate: &Path,
    allowed_roots: &[&Path],
    display: &str,
    query: Option<&str>,
    fragment: Option<&str>,
) -> Result<Url, String> {
    let canonical_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect();
    if canonical_roots.is_empty() {
        return Err(format!(
            "Blocked file path outside workspace and local:// directory: '{display}'"
        ));
    }
    let canonical_target = std::fs::canonicalize(candidate).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("File not found: '{display}'")
        } else {
            format!("Cannot access file '{display}': {err}")
        }
    })?;
    if !canonical_roots
        .iter()
        .any(|root| canonical_target.starts_with(root))
    {
        return Err(format!(
            "Blocked file path outside workspace and local:// directory: '{display}'"
        ));
    }
    if !canonical_target.is_file() {
        return Err(format!("Path is a directory, not a file: '{display}'"));
    }
    let mut url = Url::from_file_path(&canonical_target)
        .map_err(|()| format!("Cannot convert '{display}' to a file:// URL"))?;
    url.set_query(query);
    url.set_fragment(fragment);
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_http_and_https() {
        assert!(resolve_navigation_url("http://localhost:5173", None, None).is_ok());
        assert!(resolve_navigation_url("https://example.com/docs?q=1", None, None).is_ok());
    }

    #[test]
    fn blocks_dangerous_schemes() {
        for url in [
            "file:///etc/passwd",
            "chrome://settings",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            "about:blank",
            "",
        ] {
            assert!(
                resolve_navigation_url(url, None, None).is_err(),
                "expected '{url}' to be rejected"
            );
        }
    }

    #[test]
    fn allows_local_and_workspace_files_and_blocks_escapes() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        let local = dir.path().join("session/local");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let ws_file = ws.join("index.html");
        let local_file = local.join("poster.svg");
        let secret = outside.join("secret.txt");
        std::fs::write(&ws_file, "<h1>hi</h1>").unwrap();
        std::fs::write(&local_file, "<svg/>").unwrap();
        std::fs::write(&secret, "top secret").unwrap();

        // local:// with query + fragment
        let resolved_local =
            resolve_navigation_url("local://poster.svg?mode=test#top", Some(&ws), Some(&local))
                .unwrap();
        assert_eq!(resolved_local.scheme(), "file");
        assert_eq!(resolved_local.query(), Some("mode=test"));
        assert_eq!(resolved_local.fragment(), Some("top"));
        assert_eq!(
            resolved_local.to_file_path().unwrap(),
            std::fs::canonicalize(&local_file).unwrap()
        );

        // workspace relative path
        let resolved_rel =
            resolve_navigation_url("index.html", Some(&ws), Some(&local)).unwrap();
        assert_eq!(
            resolved_rel.to_file_path().unwrap(),
            std::fs::canonicalize(&ws_file).unwrap()
        );

        // file:// inside workspace and inside local/
        let ws_file_url = Url::from_file_path(&ws_file).unwrap().to_string();
        assert!(resolve_navigation_url(&ws_file_url, Some(&ws), Some(&local)).is_ok());
        let local_file_url = Url::from_file_path(&local_file).unwrap().to_string();
        assert!(resolve_navigation_url(&local_file_url, Some(&ws), Some(&local)).is_ok());

        // Escapes and dangerous schemes must remain blocked even with roots set.
        let secret_url = Url::from_file_path(&secret).unwrap().to_string();
        for blocked in [
            "local://../outside/secret.txt",
            "local://",
            "../outside/secret.txt",
            secret_url.as_str(),
            "file:///etc/passwd",
            "chrome://settings",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
            "about:blank",
        ] {
            assert!(
                resolve_navigation_url(blocked, Some(&ws), Some(&local)).is_err(),
                "expected '{blocked}' to be blocked"
            );
        }

        // Symlink inside workspace pointing outside must also be blocked.
        #[cfg(unix)]
        {
            let link = ws.join("escape.txt");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            assert!(resolve_navigation_url("escape.txt", Some(&ws), Some(&local)).is_err());
        }
    }
}
