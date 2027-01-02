//! The packs of Grammar patterns, one for some HSK levels. The first comes with Kandong; the others are
//! downloaded when they are turned on, so that they can grow and be put right without a release.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use kandong_core::grammar::{Grammar, Pack};

use crate::ai::http;
use crate::workspace;

/// Each pack's file, without its extension, and its name.
pub const PACKS: [(&str, &str); 4] = [("hsk1-2", "HSK 1–2"), ("hsk3-4", "HSK 3–4"), ("hsk5-6", "HSK 5–6"), ("hsk7-9", "HSK 7–9")];
const BUILT_IN: (&str, &str) = (PACKS[0].0, include_str!("../../grammar/hsk1-2.txt"));
/// Asked in order.
// ponytail: the second is where the packs are until they are in the first; then it can go.
const STORES: [&str; 2] = [
    "https://raw.githubusercontent.com/Tien-Cheng/kandong/main/grammar",
    "https://raw.githubusercontent.com/TheModerateCow/kandong/feat/linux/grammar",
];

pub fn folder() -> PathBuf {
    gtk::glib::user_data_dir().join("kandong/grammar")
}

/// The newest copy there is on this computer.
fn read(folder: &Path, id: &str) -> Option<Pack> {
    let built_in = (id == BUILT_IN.0).then(|| Pack::parse(BUILT_IN.1).ok()).flatten();
    let downloaded = fs::read_to_string(folder.join(format!("{id}.txt"))).ok().and_then(|text| Pack::parse(&text).ok());
    built_in.into_iter().chain(downloaded).max_by_key(|pack| pack.version)
}

/// How many patterns a pack has, if it is on this computer.
pub fn count(id: &str) -> Option<usize> {
    read(&folder(), id).map(|pack| pack.patterns.len())
}

/// Every pack on this computer, with those in `shown` to be shown.
pub fn load(shown: &[String]) -> Grammar {
    let pack = |(id, _): (&str, &str)| Some((read(&folder(), id)?, shown.iter().any(|shown| shown == id)));
    Grammar::new(PACKS.into_iter().filter_map(pack))
}

/// Downloads a pack. Blocks.
pub fn download(id: &str) -> Result<(), String> {
    fetch(&STORES, &folder(), id).map(|_| ())
}

/// Downloads newer copies of the packs that are on this computer; whether there were any. Blocks.
pub fn update() -> bool {
    let here = PACKS.into_iter().filter(|(id, _)| read(&folder(), id).is_some());
    here.fold(false, |is_newer, (id, _)| fetch(&STORES, &folder(), id).unwrap_or(false) || is_newer)
}

/// Whether what was downloaded is newer than what there was. Anything else is left where it is.
fn fetch(stores: &[&str], folder: &Path, id: &str) -> Result<bool, String> {
    let get = |store: &&str| {
        let request = http::agent(store.starts_with("http://127.0.0.1")).get(format!("{store}/{id}.txt"));
        let answer = request.config().timeout_global(Some(Duration::from_secs(20))).build().call();
        let mut answer = answer.map_err(|_| "GitHub can’t be reached".to_owned())?;
        if answer.status() != 200 {
            return Err(format!("HTTP {}", answer.status().as_u16()));
        }
        let text = answer.body_mut().with_config().limit(2_000_000).read_to_string().map_err(|error| error.to_string())?;
        Ok((Pack::parse(&text)?, text))
    };
    let mut why = String::new();
    for store in stores {
        match get(store) {
            Ok((pack, text)) => {
                if read(folder, id).is_some_and(|old| old.version >= pack.version) {
                    return Ok(false);
                }
                let saved = workspace::write(&folder.join(format!("{id}.txt")), text.as_bytes());
                return saved.map(|()| true).map_err(|error| format!("The patterns couldn’t be saved: {error}"));
            }
            Err(error) => why = error,
        }
    }
    Err(format!("The patterns couldn’t be downloaded ({why})."))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    /// A server that gives each answer once, in order.
    fn serve(answers: Vec<(u16, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                _ = stream.read(&mut [0; 4096]);
                _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        address
    }

    fn pack(version: u32) -> String {
        format!("# name: HSK 3–4\n# version: {version}\n\n把 | does\n= 把\nwhy\n把 | it\n\n# end\n")
    }

    #[test]
    fn keeps_the_newest_whole_pack() {
        let folder = std::env::temp_dir().join(format!("kandong-grammar-{}", gtk::glib::uuid_string_random()));
        let cut = pack(9).replace("# end", "");
        let store = serve(vec![(404, String::new()), (200, pack(2)), (200, pack(1)), (200, cut), (200, pack(3))]);
        let stores = [store.as_str()];
        let version = || read(&folder, "hsk3-4").map(|pack| pack.version);
        assert!(fetch(&stores, &folder, "hsk3-4").unwrap_err().contains("404"));
        assert_eq!(version(), None);
        assert_eq!((fetch(&stores, &folder, "hsk3-4"), version()), (Ok(true), Some(2)));
        assert_eq!((fetch(&stores, &folder, "hsk3-4"), version()), (Ok(false), Some(2)));
        assert!(fetch(&stores, &folder, "hsk3-4").is_err());
        assert_eq!(version(), Some(2));
        // The first store has none, so the second is asked.
        let none = serve(vec![(404, String::new())]);
        assert_eq!((fetch(&[&none, &store], &folder, "hsk3-4"), version()), (Ok(true), Some(3)));
        _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn comes_with_the_first() {
        assert!(read(Path::new("/nowhere"), "hsk1-2").is_some_and(|pack| pack.name == PACKS[0].1 && pack.patterns.len() > 50));
        assert!(read(Path::new("/nowhere"), "hsk3-4").is_none());
    }
}
