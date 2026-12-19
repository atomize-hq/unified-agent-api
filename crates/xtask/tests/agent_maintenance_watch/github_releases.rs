use super::*;

/// Resolves the seeded codex entry against canned GitHub answers and records the requests.
fn resolve_codex_releases(
    name: &str,
    tags: &[&str],
    mut release: impl FnMut(&str) -> Result<Option<String>, Error>,
) -> (Result<Vec<semver::Version>, Error>, Vec<String>) {
    let fixture = fixture_root(name);
    seed_registry(&fixture);
    let registry =
        xtask::agent_registry::AgentRegistry::load(&fixture).expect("seeded registry loads");
    let entry = registry.find("codex").expect("codex registry entry");
    let release_watch = entry
        .maintenance
        .release_watch
        .as_ref()
        .expect("codex release watch");
    let listing = serde_json::to_string(
        &tags
            .iter()
            .map(|tag| serde_json::json!({ "ref": format!("refs/tags/{tag}") }))
            .collect::<Vec<_>>(),
    )
    .expect("tag listing");

    let mut urls = Vec::new();
    let versions = watch::fetch_github_releases_with_fetcher(entry, release_watch, |url| {
        urls.push(url.to_string());
        match url.strip_prefix("https://api.github.com/repos/openai/codex/") {
            Some("git/matching-refs/tags/rust-v") => Ok(Some(listing.clone())),
            Some(path) => release(
                path.strip_prefix("releases/tags/")
                    .unwrap_or_else(|| panic!("unexpected GitHub URL {url}")),
            ),
            None => panic!("unexpected GitHub URL {url}"),
        }
    });
    (versions, urls)
}

fn published(prerelease: bool) -> Result<Option<String>, Error> {
    Ok(Some(format!(
        r#"{{"draft":false,"prerelease":{prerelease}}}"#
    )))
}

/// The releases listing is hundreds of megabytes for `openai/codex`, and GitHub answers 504 for
/// some of its pages. The tag listing is one small response, so it supplies the candidates and only
/// the newest of them are looked up.
#[test]
fn github_releases_resolve_the_two_highest_published_stable_versions() {
    let (versions, urls) = resolve_codex_releases(
        "agent-maintenance-watch-github-releases",
        &[
            "rust-v.0.0.2504291921",
            "rust-v0.100.0",
            "rust-v0.101.0-alpha.2",
            "rust-v0.99.2",
            "rust-v0.99.10",
            "rust-v0.99.9",
            "rust-v0.98.0",
            "rust-vv0.102.0",
        ],
        |tag| match tag {
            // Tagged, but never released.
            "rust-v0.100.0" => Ok(None),
            "rust-v0.99.10" => published(false),
            // Released, but not as a stable version.
            "rust-v0.99.9" => published(true),
            "rust-v0.99.2" => published(false),
            other => panic!("looked up {other} after two stable releases were found"),
        },
    );

    let mut versions = versions.expect("github release lookup succeeds");
    versions.sort();
    assert_eq!(
        versions,
        ["0.99.2".parse().unwrap(), "0.99.10".parse().unwrap()]
    );
    assert_eq!(urls.len(), 5, "one tag listing and four lookups: {urls:?}");
}

/// Skipping a release that could not be read would report an older version as the newest one.
#[test]
fn github_releases_fail_closed_when_a_release_cannot_be_read() {
    let tags = ["rust-v0.100.0", "rust-v0.99.0", "rust-v0.98.0"];
    let (versions, _) =
        resolve_codex_releases("agent-maintenance-watch-github-failure", &tags, |tag| {
            if tag == "rust-v0.100.0" {
                Err(Error::Validation("curl failed with a 504".to_string()))
            } else {
                published(false)
            }
        });
    assert!(versions.unwrap_err().to_string().contains("504"));

    let (versions, _) =
        resolve_codex_releases("agent-maintenance-watch-github-malformed", &tags, |_| {
            Ok(Some("<html>".to_string()))
        });
    assert!(versions.unwrap_err().to_string().contains("rust-v0.100.0"));
}

#[test]
fn github_releases_stop_after_a_bounded_run_of_unreleased_tags() {
    let tags: Vec<String> = (0..500).map(|minor| format!("rust-v0.{minor}.0")).collect();
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    let (versions, urls) =
        resolve_codex_releases("agent-maintenance-watch-github-bounded", &tags, |_| {
            Ok(None)
        });
    assert!(matches!(versions, Err(Error::Validation(_))));
    assert!(urls.len() < 50, "{} requests", urls.len());
}
