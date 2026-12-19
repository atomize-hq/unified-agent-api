//! Stable GitHub releases of an enrolled agent.
use semver::Version;
use serde::Deserialize;

use super::{
    percent_encode_query_value, AgentRegistryEntry, Error, ReleaseWatchMetadata,
    ReleaseWatchVersionPolicy,
};

/// Bounds the lookups when upstream tags versions it does not release.
const MAX_RELEASE_LOOKUPS: usize = 25;

#[derive(Debug, Deserialize)]
struct GithubTag {
    #[serde(rename = "ref")]
    reference: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    draft: bool,
    prerelease: bool,
}

/// Finds the highest published stable releases without reading the releases listing.
///
/// The listing carries every asset of every release: over 300 MB for `openai/codex`, with pages
/// GitHub answers 504 for. Tags are one small response, but a tag alone does not prove a release
/// (`rust-v0.177.2` never got one), so the highest stable tags are confirmed one at a time until
/// the version policy has the releases it reads.
pub(crate) fn fetch_github_releases_with_fetcher<F>(
    entry: &AgentRegistryEntry,
    release_watch: &ReleaseWatchMetadata,
    mut fetch: F,
) -> Result<Vec<Version>, Error>
where
    F: FnMut(&str) -> Result<Option<String>, Error>,
{
    let owner = release_watch.upstream.owner.as_deref().ok_or_else(|| {
        Error::Validation(format!(
            "release_watch owner missing for github_releases agent `{}`",
            entry.agent_id
        ))
    })?;
    let repo = release_watch.upstream.repo.as_deref().ok_or_else(|| {
        Error::Validation(format!(
            "release_watch repo missing for github_releases agent `{}`",
            entry.agent_id
        ))
    })?;
    let tag_prefix = release_watch
        .upstream
        .tag_prefix
        .as_deref()
        .ok_or_else(|| {
            Error::Validation(format!(
                "release_watch tag_prefix missing for github_releases agent `{}`",
                entry.agent_id
            ))
        })?;
    let repository = format!("https://api.github.com/repos/{owner}/{repo}");
    let url = format!(
        "{repository}/git/matching-refs/tags/{}",
        percent_encode_query_value(tag_prefix)
    );
    let body = fetch(&url)?.ok_or_else(|| {
        Error::Validation(format!(
            "GitHub has no tag listing for agent `{}` at {url}",
            entry.agent_id
        ))
    })?;
    let tags: Vec<GithubTag> = parse_github(&body, entry, &url)?;
    let mut candidates: Vec<(Version, &str)> = tags
        .iter()
        .filter_map(|tag| {
            let name = tag.reference.strip_prefix("refs/tags/")?;
            let version = Version::parse(name.strip_prefix(tag_prefix)?).ok()?;
            (version.pre.is_empty() && version.build.is_empty()).then_some((version, name))
        })
        .collect();
    candidates.sort();

    let needed = match release_watch.version_policy {
        ReleaseWatchVersionPolicy::LatestStableMinusOne => 2,
        ReleaseWatchVersionPolicy::UpstreamStablePointer => 1,
    };
    let mut versions = Vec::new();
    for (looked_up, (version, tag)) in candidates.into_iter().rev().enumerate() {
        if versions.len() == needed {
            break;
        }
        if looked_up == MAX_RELEASE_LOOKUPS {
            return Err(Error::Validation(format!(
                "fewer than {needed} of the {MAX_RELEASE_LOOKUPS} highest stable tags of {owner}/{repo} are published releases for agent `{}`",
                entry.agent_id
            )));
        }
        let url = format!(
            "{repository}/releases/tags/{}",
            percent_encode_query_value(tag)
        );
        let Some(body) = fetch(&url)? else {
            continue;
        };
        let release: GithubRelease = parse_github(&body, entry, &url)?;
        if !release.draft && !release.prerelease {
            versions.push(version);
        }
    }
    Ok(versions)
}

fn parse_github<T: serde::de::DeserializeOwned>(
    body: &str,
    entry: &AgentRegistryEntry,
    url: &str,
) -> Result<T, Error> {
    serde_json::from_str(body).map_err(|err| {
        Error::Validation(format!(
            "parse GitHub answer for agent `{}` from {url}: {err}",
            entry.agent_id
        ))
    })
}
