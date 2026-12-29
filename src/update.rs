//! Self-update from GitHub releases. Nothing is installed unless its signature,
//! made with a key only the publisher holds, matches the file and the version.

use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const LATEST: &str = "https://api.github.com/repos/princenrvl/Chip_Spec/releases/latest";
const DOWNLOAD_PREFIX: &str = "https://github.com/princenrvl/Chip_Spec/releases/download/";
/// Second line of `assets/update.pub`.
const PUBLIC_KEY: &str = include_str!("../assets/update.pub");

// One download per chip. `Chip_Spec-macos.zip` (both chips) stays published for 0.1.0 copies.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const ASSET: &str = "Chip_Spec-macos-arm64.zip";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const ASSET: &str = "Chip_Spec-macos-x64.zip";
#[cfg(all(windows, target_arch = "x86_64"))]
const ASSET: &str = "Chip_Spec-windows-x64.exe";
#[cfg(all(windows, target_arch = "aarch64"))]
const ASSET: &str = "Chip_Spec-windows-arm64.exe";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: Version,
    pub notes: String,
    url: String,
    signature_url: String,
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(true)
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .timeout_global(Some(std::time::Duration::from_secs(300)))
        .build()
        .into();
    agent
        .get(url)
        .header("User-Agent", "Chip_Spec")
        .call()
        .and_then(|mut r| r.body_mut().with_config().limit(100 << 20).read_to_vec())
        .map_err(|e| e.to_string())
}

/// The newer release described by GitHub's "latest release" answer, if any.
fn parse_latest(json: &[u8], current: &Version, asset: &str) -> Result<Option<Release>, String> {
    let v: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("release has no tag")?;
    let version = Version::parse(tag.trim_start_matches('v')).map_err(|e| e.to_string())?;
    if version <= *current {
        return Ok(None);
    }
    let link = |name: &str| {
        v["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["name"].as_str() == Some(name))
            .and_then(|a| a["browser_download_url"].as_str())
            .filter(|u| u.starts_with(DOWNLOAD_PREFIX))
            .map(str::to_string)
            .ok_or(format!("release {version} has no {name}"))
    };
    Ok(Some(Release {
        url: link(asset)?,
        signature_url: link(&format!("{asset}.minisig"))?,
        notes: v["body"].as_str().unwrap_or_default().to_string(),
        version,
    }))
}

pub fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo version is valid semver")
}

pub fn check() -> Result<Option<Release>, String> {
    parse_latest(&get(LATEST)?, &current(), ASSET)
}

/// Checks the signature, and that it was made for this asset and version, so an
/// older or different signed file cannot be passed off as the update.
fn verify(data: &[u8], signature: &str, key: &str, asset: &str, version: &Version) -> Result<(), String> {
    let key_line = key.lines().last().unwrap_or_default().trim();
    let key = PublicKey::from_base64(key_line).map_err(|e| e.to_string())?;
    let signature = Signature::decode(signature).map_err(|e| e.to_string())?;
    key.verify(data, &signature, false)
        .map_err(|_| "the download's signature does not match".to_string())?;
    if signature.trusted_comment() != format!("{asset} v{version}") {
        return Err("the download was signed for a different file or version".to_string());
    }
    Ok(())
}

/// Downloads, verifies, replaces this app and starts the new one. Exits on success.
pub fn install(release: &Release) -> Result<(), String> {
    let data = get(&release.url)?;
    let signature = String::from_utf8(get(&release.signature_url)?).map_err(|e| e.to_string())?;
    verify(&data, &signature, PUBLIC_KEY, ASSET, &release.version)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    replace_and_restart(&exe, &data)
}

#[cfg(target_os = "macos")]
fn replace_and_restart(exe: &Path, zip: &[u8]) -> Result<(), String> {
    // .../Chip_Spec.app/Contents/MacOS/Chip_Spec
    let app = exe
        .ancestors()
        .nth(3)
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .ok_or("this copy is not inside Chip_Spec.app, so it cannot update itself")?;
    if app.to_string_lossy().contains("/AppTranslocation/") {
        return Err("move Chip_Spec to the Applications folder, open it again, then update".to_string());
    }
    let parent = app.parent().ok_or("app has no parent folder")?;
    let staging = parent.join(format!(".Chip_Spec-update-{}", std::process::id()));
    let result = swap_bundle(app, &staging, zip);
    // The running program stays usable after its folder is removed.
    let _ = std::fs::remove_dir_all(&staging);
    result?;
    Command::new("/usr/bin/open")
        .arg("-n")
        .arg(app)
        .spawn()
        .map_err(|e| e.to_string())?;
    std::process::exit(0);
}

#[cfg(target_os = "macos")]
fn swap_bundle(app: &Path, staging: &Path, zip: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| format!("cannot write next to the app: {e}");
    std::fs::create_dir_all(staging).map_err(io)?;
    let archive = staging.join("update.zip");
    std::fs::write(&archive, zip).map_err(io)?;
    let unzipped = Command::new("/usr/bin/ditto")
        .args(["-x", "-k"])
        .arg(&archive)
        .arg(staging)
        .status()
        .map_err(io)?;
    let new = staging.join("Chip_Spec.app");
    if !unzipped.success() || !new.join("Contents/MacOS/Chip_Spec").is_file() {
        return Err("the downloaded archive is not a Chip_Spec app".to_string());
    }
    let old = staging.join("old.app");
    std::fs::rename(app, &old).map_err(io)?;
    if let Err(e) = std::fs::rename(&new, app) {
        std::fs::rename(&old, app).map_err(io)?;
        return Err(io(e));
    }
    Ok(())
}

#[cfg(windows)]
fn replace_and_restart(exe: &Path, data: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| format!("cannot replace the program: {e}");
    let new = exe.with_extension("new");
    std::fs::write(&new, data).map_err(io)?;
    let replaced = self_replace::self_replace(&new);
    let _ = std::fs::remove_file(&new);
    replaced.map_err(io)?;
    Command::new(exe).spawn().map_err(io)?;
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with a throwaway key, only for these tests: see tests/fixtures.
    const TEST_KEY: &str = include_str!("../tests/fixtures/test.pub");
    const TEST_SIG: &str = include_str!("../tests/fixtures/payload.minisig");
    const PAYLOAD: &[u8] = include_bytes!("../tests/fixtures/payload");

    #[test]
    fn accepts_only_the_signed_file_and_version() {
        let v = Version::new(9, 9, 9);
        assert!(verify(PAYLOAD, TEST_SIG, TEST_KEY, "asset.zip", &v).is_ok());
        assert!(verify(b"tampered", TEST_SIG, TEST_KEY, "asset.zip", &v).is_err());
        assert!(verify(PAYLOAD, TEST_SIG, TEST_KEY, "other.zip", &v).is_err());
        assert!(verify(PAYLOAD, TEST_SIG, TEST_KEY, "asset.zip", &Version::new(9, 9, 8)).is_err());
        assert!(verify(PAYLOAD, TEST_SIG, PUBLIC_KEY, "asset.zip", &v).is_err());
    }

    #[test]
    fn offers_only_newer_releases_from_this_repo() {
        let release = |host: &str| {
            format!(
                r#"{{"tag_name":"v0.2.0","body":"Notes","assets":[
                {{"name":"a.zip","browser_download_url":"{host}a.zip"}},
                {{"name":"a.zip.minisig","browser_download_url":"{host}a.zip.minisig"}}]}}"#
            )
        };
        let good = release(DOWNLOAD_PREFIX);
        let found = parse_latest(good.as_bytes(), &Version::new(0, 1, 0), "a.zip")
            .unwrap()
            .unwrap();
        assert_eq!(found.notes, "Notes");
        assert!(parse_latest(good.as_bytes(), &Version::new(0, 2, 0), "a.zip")
            .unwrap()
            .is_none());
        let elsewhere = release("https://example.com/");
        assert!(parse_latest(elsewhere.as_bytes(), &Version::new(0, 1, 0), "a.zip").is_err());
    }
}
