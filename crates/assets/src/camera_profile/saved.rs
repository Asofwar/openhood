use std::{
    env, fs,
    path::{Path, PathBuf},
};

fn folder(variable: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

/// The folder where OpenHood keeps the options that the player saved in it.
pub fn device_folder() -> Option<PathBuf> {
    Some(folder("OPENHOOD_BOOT_SCRATCH")?.join("device"))
}

/// The options that a start of the game uses: `Options.ini` as OpenHood saved
/// it, otherwise the one of the player's profile, which is only read.
pub fn saved_options() -> Option<String> {
    options_in([device_folder(), folder("OPENHOOD_USER_DIR")])
}

/// `DeviceConfig.log` of the player's profile with the defaults of the device,
/// or an empty text without it.
pub fn device_defaults() -> String {
    folder("OPENHOOD_USER_DIR")
        .and_then(|user| fs::read_to_string(user.join("DeviceConfig.log")).ok())
        .unwrap_or_default()
}

/// The first readable file counts as a whole: the two are never mixed.
fn options_in(folders: [Option<impl AsRef<Path>>; 2]) -> Option<String> {
    let data = folders
        .into_iter()
        .flatten()
        .find_map(|folder| fs::read(folder.as_ref().join("Options.ini")).ok())?;
    Some(String::from_utf8_lossy(&data).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_options_replace_the_profile_of_the_player() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let [device, user] = ["device", "user"].map(|name| root.path().join(name));
        let read = || options_in([Some(&device), Some(&user)]);
        assert_eq!(read(), None);
        let profile = "\u{feff}[options]\r\ntexturequality = 3\r\ntreequality = 3\r\n";
        fs::create_dir_all(&user)?;
        fs::write(user.join("Options.ini"), profile)?;
        assert_eq!(read().as_deref(), Some(profile));
        assert_eq!(options_in([None, Some(&user)]).as_deref(), Some(profile));
        let saved = "[options]\r\ntexturequality = 1\r\n";
        fs::create_dir_all(&device)?;
        fs::write(device.join("Options.ini"), saved)?;
        assert_eq!(read().as_deref(), Some(saved));
        assert_eq!(options_in([Some(&device), None]).as_deref(), Some(saved));
        assert_eq!(fs::read_to_string(user.join("Options.ini"))?, profile);
        Ok(())
    }
}
