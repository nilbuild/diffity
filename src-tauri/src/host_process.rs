use std::ffi::{OsStr, OsString};

const APPRUN_VARS: &[&str] = &[
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "PYTHONHOME",
    "PYTHONDONTWRITEBYTECODE",
    "GTK_DATA_PREFIX",
    "GTK_THEME",
    "GTK_EXE_PREFIX",
    "GTK_PATH",
    "GTK_IM_MODULE_FILE",
    "GDK_PIXBUF_MODULE_FILE",
    "GIO_MODULE_DIR",
    "GI_TYPELIB_PATH",
];

const APPRUN_LISTS: &[&str] = &[
    "PATH",
    "LD_LIBRARY_PATH",
    "PYTHONPATH",
    "XDG_DATA_DIRS",
    "PERLLIB",
    "GSETTINGS_SCHEMA_DIR",
    "QT_PLUGIN_PATH",
    "GST_PLUGIN_SYSTEM_PATH",
    "GST_PLUGIN_SYSTEM_PATH_1_0",
];

#[derive(Debug, Default, PartialEq)]
pub struct HostEnv {
    pub remove: Vec<&'static str>,
    pub set: Vec<(&'static str, OsString)>,
    pub dir: Option<std::path::PathBuf>,
}

pub fn is_apprun_var(key: &str) -> bool {
    APPRUN_VARS.contains(&key)
}

pub fn is_apprun_list(key: &str) -> bool {
    APPRUN_LISTS.contains(&key)
}

fn in_mount(entry: &OsStr, appdir: Option<&OsStr>) -> bool {
    let entry = entry.to_string_lossy();
    if entry.contains("/.mount_") {
        return true;
    }
    appdir.map(OsStr::to_string_lossy).is_some_and(|dir| !dir.is_empty() && entry.starts_with(dir.as_ref()))
}

pub fn mount_entries(value: &OsStr, appdir: Option<&OsStr>) -> Vec<OsString> {
    std::env::split_paths(value).filter(|entry| in_mount(entry.as_os_str(), appdir)).map(Into::into).collect()
}

fn host_entries(value: &OsStr, appdir: Option<&OsStr>) -> Vec<OsString> {
    std::env::split_paths(value)
        .filter(|entry| !entry.as_os_str().is_empty() && !in_mount(entry.as_os_str(), appdir))
        .map(Into::into)
        .collect()
}

pub fn host_env_from(vars: impl IntoIterator<Item = (OsString, OsString)>) -> HostEnv {
    let vars: Vec<(OsString, OsString)> = vars.into_iter().collect();
    let appdir = vars.iter().find(|(k, _)| k == "APPDIR").map(|(_, v)| v.as_os_str());
    let mut env = HostEnv::default();
    for (key, value) in &vars {
        let Some(key) = key.to_str() else {
            continue;
        };
        if let Some(name) = APPRUN_VARS.iter().find(|name| **name == key) {
            env.remove.push(name);
            continue;
        }
        let Some(name) = APPRUN_LISTS.iter().find(|name| **name == key) else {
            continue;
        };
        let kept = host_entries(value, appdir);
        if kept.is_empty() {
            env.remove.push(name);
            continue;
        }
        let joined = std::env::join_paths(&kept).unwrap_or_default();
        if joined != *value {
            env.set.push((name, joined));
        }
    }
    env
}

#[cfg(target_os = "linux")]
pub fn in_appimage() -> bool {
    crate::appimage::running()
}

#[cfg(not(target_os = "linux"))]
pub fn in_appimage() -> bool {
    false
}

fn launch_dir() -> Option<std::path::PathBuf> {
    ["OWD", "HOME"].iter().filter_map(std::env::var_os).map(std::path::PathBuf::from).find(|dir| dir.is_dir())
}

pub fn host_env() -> Option<HostEnv> {
    if !in_appimage() {
        return None;
    }
    let mut env = host_env_from(std::env::vars_os());
    env.dir = launch_dir();
    Some(env)
}

pub fn command(program: impl AsRef<OsStr>) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    if let Some(env) = host_env() {
        for name in env.remove {
            cmd.env_remove(name);
        }
        cmd.envs(env.set);
        if let Some(dir) = env.dir {
            cmd.current_dir(dir);
        }
    }
    cmd
}

pub fn tokio_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    if let Some(env) = host_env() {
        for name in env.remove {
            cmd.env_remove(name);
        }
        cmd.envs(env.set);
        if let Some(dir) = env.dir {
            cmd.current_dir(dir);
        }
    }
    cmd
}

pub fn through_env(program: String, args: Vec<String>) -> (String, Vec<String>, Vec<(String, String)>) {
    let Some(env) = host_env() else {
        return (program, args, Vec::new());
    };
    let mut wrapped: Vec<String> = env.remove.iter().flat_map(|name| ["-u".to_string(), (*name).to_string()]).collect();
    if let Some(dir) = env.dir {
        wrapped.extend(["-C".to_string(), dir.to_string_lossy().into_owned()]);
    }
    wrapped.push(program);
    wrapped.extend(args);
    let set = env.set.into_iter().map(|(name, value)| (name.to_string(), value.to_string_lossy().into_owned())).collect();
    ("/usr/bin/env".into(), wrapped, set)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
    }

    #[test]
    fn strips_apprun_paths_and_variables() {
        let env = host_env_from(vars(&[
            ("APPDIR", "/tmp/.mount_DiffitXYZ"),
            ("PATH", "/tmp/.mount_DiffitXYZ/usr/bin/:/tmp/.mount_DiffitXYZ/bin/:/home/u/.nvm/bin:/usr/bin"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_DiffitXYZ/usr/lib/:"),
            ("XDG_DATA_DIRS", "/tmp/.mount_DiffitXYZ/usr/share:/usr/share:/usr/local/share"),
            ("PYTHONHOME", "/tmp/.mount_DiffitXYZ/usr/"),
            ("HOME", "/home/u"),
        ]));
        assert_eq!(env.remove, vec!["APPDIR", "LD_LIBRARY_PATH", "PYTHONHOME"]);
        assert_eq!(
            env.set,
            vec![("PATH", OsString::from("/home/u/.nvm/bin:/usr/bin")), ("XDG_DATA_DIRS", OsString::from("/usr/share:/usr/local/share"))]
        );
    }

    #[test]
    fn strips_entries_left_by_an_earlier_mount() {
        let env = host_env_from(vars(&[
            ("APPDIR", "/tmp/.mount_DiffitNEW"),
            ("PATH", "/tmp/.mount_DiffitNEW/usr/bin/:/tmp/.mount_DiffitOLD/usr/bin/:/usr/bin"),
        ]));
        assert_eq!(env.set, vec![("PATH", OsString::from("/usr/bin"))]);
    }

    #[test]
    fn leaves_a_clean_environment_alone() {
        let env = host_env_from(vars(&[("PATH", "/usr/bin:/bin"), ("HOME", "/home/u")]));
        assert_eq!(env, HostEnv::default());
    }

    #[test]
    fn finds_mount_entries() {
        let appdir = OsString::from("/opt/extracted");
        let found = mount_entries(OsStr::new("/opt/extracted/usr/bin:/usr/bin:/tmp/.mount_X/bin"), Some(&appdir));
        assert_eq!(found, vec![OsString::from("/opt/extracted/usr/bin"), OsString::from("/tmp/.mount_X/bin")]);
    }
}
