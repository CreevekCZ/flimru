//! Project support is separate from the SDK's device-level `isSupported`.
//! Match Flutter's project checks without running a build or Dart daemon.
use crate::{
    config::{LaunchConfig, LaunchFile},
    device::Device,
    project,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Platform {
    Android,
    Ios,
    Web,
    Macos,
    Linux,
    Windows,
}

impl Platform {
    fn of(device: &Device) -> Option<Self> {
        // Flutter describes the Designed for iPad runner as darwin even
        // though it launches an iOS app.
        if device.id == "mac-designed-for-ipad" {
            return Some(Self::Ios);
        }
        match device.platform.split('-').next()? {
            "android" => Some(Self::Android),
            "ios" => Some(Self::Ios),
            "web" => Some(Self::Web),
            "darwin" | "macos" => Some(Self::Macos),
            "linux" => Some(Self::Linux),
            "windows" => Some(Self::Windows),
            _ => match device.id.as_str() {
                "chrome" | "edge" | "web-server" => Some(Self::Web),
                "macos" => Some(Self::Macos),
                "linux" => Some(Self::Linux),
                "windows" => Some(Self::Windows),
                _ => None,
            },
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Android => "Android",
            Self::Ios => "iOS",
            Self::Web => "web",
            Self::Macos => "macOS",
            Self::Linux => "Linux",
            Self::Windows => "Windows",
        }
    }
}

/// Keep unfamiliar layouts and custom device types usable. Only reject a
/// platform when there is positive evidence of a platform-specific project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Platforms {
    known: bool,
    android: bool,
    ios: bool,
    web: bool,
    macos: bool,
    linux: bool,
    windows: bool,
}

impl Platforms {
    pub fn detect(workspace: &Path, cwd: &Path) -> Self {
        // A launch file can cover several Flutter apps. Resolve each cwd
        // independently, stopping at a nested package or checkout boundary.
        for dir in cwd.ancestors() {
            let android = dir.join("android").is_dir();
            let ios = dir.join("ios").is_dir();
            let web = dir.join("web").is_dir();
            let macos = dir.join("macos").is_dir();
            let linux = dir.join("linux").is_dir();
            let windows = dir.join("windows").is_dir();
            let known = android || ios || web || macos || linux || windows;
            if known
                || dir == workspace
                || !dir.starts_with(workspace)
                || dir.join("pubspec.yaml").is_file()
                || dir.join(".git").exists()
            {
                let module = !(android && ios) && project::is_module(dir);
                return Self {
                    known: known || module,
                    android: android || module,
                    ios: ios || module,
                    web: web && dir.join("web/index.html").is_file(),
                    macos,
                    linux,
                    windows: windows && dir.join("windows/CMakeLists.txt").is_file(),
                };
            }
        }
        Self::default()
    }

    pub fn incompatible(self, device: &Device) -> Option<&'static str> {
        if !self.known || device.id == "flutter-tester" {
            return None;
        }
        let platform = Platform::of(device)?;
        let supported = match platform {
            Platform::Android => self.android,
            Platform::Ios => self.ios,
            Platform::Web => self.web,
            Platform::Macos => self.macos,
            Platform::Linux => self.linux,
            Platform::Windows => self.windows,
        };
        (!supported).then(|| platform.name())
    }

    fn union(self, other: Self) -> Self {
        Self {
            known: self.known && other.known,
            android: self.android || other.android,
            ios: self.ios || other.ios,
            web: self.web || other.web,
            macos: self.macos || other.macos,
            linux: self.linux || other.linux,
            windows: self.windows || other.windows,
        }
    }
}

/// A picker shows the union of app platforms. A launch still has to pass
/// preflight in its own cwd, including after a worktree switch.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    directories: HashMap<PathBuf, Platforms>,
    combined: Platforms,
}

impl Catalog {
    pub fn detect(launch: &LaunchFile) -> Self {
        let mut directories = HashMap::new();
        let mut last = None;
        for config in &launch.configurations {
            // Most catalogs use the same cwd for every configuration.
            if last == Some(config.cwd.as_os_str()) || !config.needs_device() {
                continue;
            }
            last = Some(config.cwd.as_os_str());
            if !directories.contains_key(&config.cwd) && config.cwd.is_dir() {
                directories.insert(
                    config.cwd.clone(),
                    Platforms::detect(&launch.workspace, &config.cwd),
                );
            }
        }
        if directories.is_empty() {
            directories.insert(
                launch.workspace.clone(),
                Platforms::detect(&launch.workspace, &launch.workspace),
            );
        }
        let combined = directories
            .values()
            .copied()
            .reduce(Platforms::union)
            .unwrap_or_default();
        Self {
            directories,
            combined,
        }
    }

    pub fn for_config(&self, config: &LaunchConfig) -> Platforms {
        self.directories
            .get(&config.cwd)
            .copied()
            .unwrap_or_default()
    }

    pub fn incompatible(&self, device: &Device) -> Option<&'static str> {
        self.combined.incompatible(device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn target(id: &str, platform: &str) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            platform: platform.into(),
            modes: Default::default(),
            available: true,
            favorite: false,
        }
    }

    #[test]
    fn mobile_desktop_and_web_follow_flutter_project_markers() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let targets = [
            ("android", target("phone", "android-arm64")),
            ("ios", target("sim", "ios")),
            ("macos", target("macos", "darwin")),
            ("linux", target("linux", "linux-x64")),
            ("windows", target("windows", "windows-arm64")),
            ("web", target("chrome", "web-javascript")),
        ];
        for (dir, _) in &targets {
            let folder = root.join(dir);
            fs::create_dir(&folder)?;
            if let Some(file) = match *dir {
                "web" => Some("index.html"),
                "windows" => Some("CMakeLists.txt"),
                _ => None,
            } {
                let incomplete = Platforms::detect(root, root);
                assert!(
                    targets
                        .iter()
                        .all(|(_, d)| incomplete.incompatible(d).is_some())
                );
                fs::write(folder.join(file), "")?;
            }
            let support = Platforms::detect(root, root);
            for (other, device) in &targets {
                assert_eq!(
                    support.incompatible(device).is_none(),
                    dir == other,
                    "{dir}: {other}"
                );
            }
            assert_eq!(
                support
                    .incompatible(&target("mac-designed-for-ipad", "darwin"))
                    .is_none(),
                *dir == "ios"
            );
            for id in ["web-server", "edge", "chrome"] {
                assert_eq!(
                    support.incompatible(&target(id, "custom")).is_none(),
                    *dir == "web"
                );
            }
            assert!(
                support
                    .incompatible(&target("flutter-tester", "tester"))
                    .is_none()
            );
            assert!(
                support
                    .incompatible(&target("my-custom", "custom"))
                    .is_none()
            );
            fs::remove_dir_all(folder)?;
        }
        Ok(())
    }

    #[test]
    fn modules_and_unknown_layouts_stay_usable() -> std::io::Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let mobile = [target("phone", "ios"), target("tablet", "android-x64")];
        let web = target("edge", "web-javascript");
        let unknown = Platforms::detect(root, root);
        assert!(unknown.incompatible(&web).is_none());
        fs::write(root.join("pubspec.yaml"), "flutter:\n  module: {}\n")?;
        let module = Platforms::detect(root, root);
        assert!(mobile.iter().all(|d| module.incompatible(d).is_none()));
        assert!(module.incompatible(&web).is_some());
        Ok(())
    }

    #[test]
    fn nested_app_cwds_use_their_own_platforms_and_ignore_device_less_tests() -> anyhow::Result<()>
    {
        let project = tempfile::tempdir()?;
        let root = project.path().canonicalize()?;
        fs::create_dir_all(root.join("site/web"))?;
        fs::write(root.join("site/web/index.html"), "")?;
        fs::create_dir_all(root.join("mobile/ios"))?;
        fs::create_dir_all(root.join("mobile/lib"))?;
        fs::write(root.join("mobile/pubspec.yaml"), "name: mobile\n")?;
        fs::create_dir(root.join("android"))?;
        let launch = LaunchFile::parse(
            r#"{"configurations":[{"name":"Website","cwd":"site"},{"name":"Phone","cwd":"mobile/lib"},{"name":"Tests","program":"test"}]}"#,
            &root.join("launch.json"),
            &root,
        )?;
        let catalog = Catalog::detect(&launch);
        let phone = target("phone", "ios");
        let web = target("chrome", "web-javascript");
        assert!(catalog.incompatible(&phone).is_none());
        assert!(catalog.incompatible(&web).is_none());
        assert!(
            catalog
                .incompatible(&target("tablet", "android-arm"))
                .is_some()
        );
        assert!(
            catalog
                .for_config(&launch.configurations[0])
                .incompatible(&phone)
                .is_some()
        );
        assert!(
            catalog
                .for_config(&launch.configurations[1])
                .incompatible(&web)
                .is_some()
        );
        Ok(())
    }
}
