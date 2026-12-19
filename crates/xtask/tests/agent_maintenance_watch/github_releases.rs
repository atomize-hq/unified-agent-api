use xtask::agent_registry::ReleaseWatchVersionPolicy::{
    self, LatestStableMinusOne, UpstreamStablePointer,
};

use super::*;

/// Resolves the seeded codex entry against canned GitHub answers and records the requests.
fn resolve_codex_releases(
    name: &str,
    policy: ReleaseWatchVersionPolicy,
    tags: &[&str],
    mut release: impl FnMut(&str) -> Result<Option<String>, Error>,
) -> (Result<Vec<semver::Version>, Error>, Vec<String>) {
    let fixture = fixture_root(name);
    seed_registry(&fixture);
    let registry =
        xtask::agent_registry::AgentRegistry::load(&fixture).expect("seeded registry loads");
    let entry = registry.find("codex").expect("codex registry entry");
    let mut release_watch = entry
        .maintenance
        .release_watch
        .clone()
        .expect("codex release watch");
    release_watch.version_policy = policy;
    let listing = serde_json::to_string(
        &tags
            .iter()
            .map(|tag| serde_json::json!({ "ref": format!("refs/tags/{tag}") }))
            .collect::<Vec<_>>(),
    )
    .expect("tag listing");

    let mut urls = Vec::new();
    let versions = watch::fetch_github_releases_with_fetcher(entry, &release_watch, |url| {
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

fn release(draft: bool, prerelease: bool) -> Result<Option<String>, Error> {
    Ok(Some(format!(
        r#"{{"draft":{draft},"prerelease":{prerelease}}}"#
    )))
}

fn published() -> Result<Option<String>, Error> {
    release(false, false)
}

/// The releases listing is hundreds of megabytes for `openai/codex`, and GitHub answers 504 for
/// some of its pages. The tag listing is one small response, so it supplies the candidates and only
/// the newest of them are looked up.
#[test]
fn github_releases_resolve_the_two_highest_published_stable_versions() {
    let (versions, urls) = resolve_codex_releases(
        "agent-maintenance-watch-github-releases",
        LatestStableMinusOne,
        &[
            "rust-v.0.0.2504291921",
            "rust-v0.100.0",
            "rust-v0.101.0-alpha.2",
            "rust-v0.99.2",
            "rust-v0.99.10",
            "rust-v0.99.9",
            "rust-v0.99.8",
            "rust-v0.98.0",
            "rust-v0.103.0+build.1",
            "rust-vv0.102.0",
        ],
        |tag| match tag {
            // Tagged, but never released.
            "rust-v0.100.0" => Ok(None),
            "rust-v0.99.10" => published(),
            // Released, but not as a stable version.
            "rust-v0.99.9" => release(false, true),
            "rust-v0.99.8" => release(true, false),
            "rust-v0.99.2" => published(),
            other => panic!("looked up {other} after two stable releases were found"),
        },
    );

    let mut versions = versions.expect("github release lookup succeeds");
    versions.sort();
    assert_eq!(
        versions,
        ["0.99.2".parse().unwrap(), "0.99.10".parse().unwrap()]
    );
    assert_eq!(urls.len(), 6, "one tag listing and five lookups: {urls:?}");
}

/// Skipping a release that could not be read would report an older version as the newest one.
#[test]
fn github_releases_fail_closed_when_a_release_cannot_be_read() {
    let tags = ["rust-v0.100.0", "rust-v0.99.0", "rust-v0.98.0"];
    let (versions, _) = resolve_codex_releases(
        "agent-maintenance-watch-github-failure",
        LatestStableMinusOne,
        &tags,
        |tag| {
            if tag == "rust-v0.100.0" {
                Err(Error::Validation("curl failed with a 504".to_string()))
            } else {
                published()
            }
        },
    );
    assert!(versions.unwrap_err().to_string().contains("504"));

    let (versions, _) = resolve_codex_releases(
        "agent-maintenance-watch-github-malformed",
        LatestStableMinusOne,
        &tags,
        |_| Ok(Some("<html>".to_string())),
    );
    assert!(versions.unwrap_err().to_string().contains("rust-v0.100.0"));
}

#[test]
fn github_releases_stop_after_a_bounded_run_of_unreleased_tags() {
    let tags: Vec<String> = (0..500).map(|minor| format!("rust-v0.{minor}.0")).collect();
    let tags: Vec<&str> = tags.iter().map(String::as_str).collect();
    let (versions, urls) = resolve_codex_releases(
        "agent-maintenance-watch-github-bounded",
        LatestStableMinusOne,
        &tags,
        |_| Ok(None),
    );
    assert!(matches!(versions, Err(Error::Validation(_))));
    assert!(urls.len() < 50, "{} requests", urls.len());
}

#[test]
fn the_stable_pointer_policy_needs_only_the_highest_release() {
    let (versions, urls) = resolve_codex_releases(
        "agent-maintenance-watch-github-pointer",
        UpstreamStablePointer,
        &["rust-v0.98.0", "rust-v0.99.0"],
        |tag| match tag {
            "rust-v0.99.0" => published(),
            other => panic!("looked up {other} after the highest release was found"),
        },
    );
    assert_eq!(
        versions.expect("github release lookup succeeds"),
        ["0.99.0".parse().unwrap()]
    );
    assert_eq!(urls.len(), 2);
}
