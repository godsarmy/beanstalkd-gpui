use std::{
    fs, io,
    net::Ipv6Addr,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
}

impl Profile {
    pub fn from_fields(name: &str, host: &str, port: &str) -> Result<Self, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("Enter a connection name.".into());
        }

        let host = host.trim();
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .filter(|host| host.parse::<Ipv6Addr>().is_ok())
            .unwrap_or(host);
        if host.parse::<Ipv6Addr>().is_err()
            && (host.is_empty()
                || !host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte)))
        {
            return Err("Enter a hostname or IP address in Host and put the port in Port.".into());
        }
        let port = port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| "Enter a port from 1 to 65535.".to_string())?;
        Ok(Self {
            name: name.into(),
            host: host.into(),
            port,
        })
    }

    pub fn address(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profiles {
    pub entries: Vec<Profile>,
    pub active: Option<usize>,
    #[serde(default)]
    pub recent: Vec<usize>,
    #[serde(default)]
    pub appearance: Appearance,
}

impl Profiles {
    pub fn active_profile(&self) -> Option<&Profile> {
        self.active.and_then(|index| self.entries.get(index))
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.active = index;
        if let Some(index) = index {
            self.record_recent(index);
        }
    }

    fn record_recent(&mut self, index: usize) {
        self.recent.retain(|previous| *previous != index);
        self.recent.insert(0, index);
        self.recent.truncate(3);
    }

    pub fn save_profile(&mut self, index: Option<usize>, profile: Profile) -> Result<(), String> {
        if self.entries.iter().enumerate().any(|(entry_index, entry)| {
            Some(entry_index) != index && entry.name.eq_ignore_ascii_case(&profile.name)
        }) {
            return Err("A connection with this name already exists.".into());
        }
        let index = match index {
            Some(index) => {
                self.entries[index] = profile;
                index
            }
            None => {
                self.entries.push(profile);
                self.entries.len() - 1
            }
        };
        self.active = Some(index);
        Ok(())
    }

    pub fn remove(&mut self, index: usize) {
        self.entries.remove(index);
        self.recent.retain(|recent| *recent != index);
        for recent in &mut self.recent {
            if *recent > index {
                *recent -= 1;
            }
        }
        self.active = match self.active {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            active => active,
        };
    }
}

pub fn config_path() -> Result<PathBuf, String> {
    dirs::config_dir()
        .map(|dir| dir.join("beanstalkd-gpui").join("connections.json"))
        .ok_or_else(|| "Could not locate the user configuration directory.".into())
}

pub fn load(path: &Path) -> Result<Profiles, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Profiles::default()),
        Err(error) => return Err(error.to_string()),
    };
    let stored: Profiles =
        serde_json::from_reader(io::BufReader::new(file)).map_err(|error| error.to_string())?;

    let mut profiles = Profiles::default();
    for profile in stored.entries {
        let entry = Profile::from_fields(&profile.name, &profile.host, &profile.port.to_string())?;
        profiles.save_profile(None, entry)?;
    }
    if stored
        .active
        .is_some_and(|index| index >= profiles.entries.len())
    {
        return Err("The last-used connection no longer exists.".into());
    }
    for index in stored.recent.into_iter().rev() {
        if index < profiles.entries.len() {
            profiles.record_recent(index);
        }
    }
    profiles.select(stored.active);
    profiles.appearance = stored.appearance;
    Ok(profiles)
}

pub fn save(path: &Path, profiles: &Profiles) -> Result<(), String> {
    let dir = path
        .parent()
        .ok_or_else(|| "Could not locate the configuration directory.".to_string())?;
    fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let mut temporary = tempfile::NamedTempFile::new_in(dir).map_err(|error| error.to_string())?;
    serde_json::to_writer_pretty(&mut temporary, profiles).map_err(|error| error.to_string())?;
    temporary.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_connection_fields_and_formats_ipv6() {
        let profile = Profile::from_fields(" Local ", "[::1]", "11300").unwrap();
        assert_eq!(profile.name, "Local");
        assert_eq!(profile.host, "::1");
        assert_eq!(profile.address(), "[::1]:11300");
        assert!(Profile::from_fields("", "localhost", "11300").is_err());
        assert!(Profile::from_fields("Local", "localhost:11300", "11300").is_err());
        assert!(Profile::from_fields("Local", "[localhost]", "11300").is_err());
        assert!(Profile::from_fields("Local", "localhost", "0").is_err());
        assert!(Profile::from_fields("Local", "localhost", "65536").is_err());
    }

    #[test]
    fn records_three_distinct_recent_profiles_and_reindexes_on_removal() {
        let mut profiles = Profiles::default();
        for port in 11300..11304 {
            let profile =
                Profile::from_fields(&format!("Queue {port}"), "localhost", &port.to_string())
                    .unwrap();
            profiles.save_profile(None, profile).unwrap();
            profiles.select(profiles.active);
        }
        assert_eq!(profiles.recent, [3, 2, 1]);
        profiles.select(Some(2));
        profiles.select(None);
        assert_eq!(profiles.recent, [2, 3, 1]);
        profiles.remove(2);
        assert_eq!(profiles.recent, [2, 1]);
    }

    #[test]
    fn restores_appearance_and_defaults_for_existing_configs() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("connections.json");
        fs::write(&path, r#"{"entries":[],"active":null}"#).unwrap();
        let mut profiles = load(&path).unwrap();
        assert_eq!(profiles.appearance, Appearance::System);
        profiles.appearance = Appearance::Dark;
        save(&path, &profiles).unwrap();
        assert_eq!(load(&path).unwrap().appearance, Appearance::Dark);
    }

    #[test]
    fn saves_edits_and_restores_the_last_used_profile() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("app").join("connections.json");
        let mut profiles = load(&path).unwrap();
        let local = Profile::from_fields("Local", "localhost", "11300").unwrap();
        let remote = Profile::from_fields("Remote", "queue.example.org", "12345").unwrap();
        profiles.save_profile(None, local.clone()).unwrap();
        profiles.save_profile(None, remote.clone()).unwrap();
        profiles.active = Some(0);
        save(&path, &profiles).unwrap();
        assert_eq!(load(&path).unwrap().active_profile(), Some(&local));

        let edited = Profile::from_fields("Remote", "other.example.org", "11300").unwrap();
        profiles.save_profile(Some(1), edited.clone()).unwrap();
        assert!(profiles.save_profile(Some(0), remote).is_err());
        profiles.remove(0);
        save(&path, &profiles).unwrap();
        assert_eq!(load(&path).unwrap().active_profile(), Some(&edited));
        profiles.remove(0);
        save(&path, &profiles).unwrap();
        assert_eq!(load(&path).unwrap(), Profiles::default());
    }
}
