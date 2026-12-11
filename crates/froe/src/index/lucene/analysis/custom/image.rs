//! The files the pinned image ships with Oak, as the Sling process sees
//! them: the user `sling` (uid and gid 999) in the working directory
//! `/opt/sling`. Only two trees are Oak's rather than the deployment's: the
//! JDK (`/opt/java/openjdk`) and the bundles (`/opt/sling/artifacts`).
//! `data/image/files/` lists every entry of those trees and of the
//! directories above them, with type, mode, owner and size (symbolic links
//! with their targets), and carries the bytes of each file `sling` can read
//! up to where an XML reader must stop. `data/image/README.md` says which.
//!
//! [`open_url_file`] opens a path as a `file:` URL's `FileURLConnection`
//! does: a directory as its listing, a file through `FileInputStream`,
//! failing with the `FileNotFoundException` the JVM throws. Any other path
//! is the deployment's file system: whether it exists and what it holds
//! depend on the deployment, not on Oak, so a walk that reaches one is
//! refused, naming it. So are bytes past the carried ones.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The listing: `<shared> <suffix> <type> <mode> <uid> <gid> <size | -> target> [<carried>]`.
const LISTING: &str = include_str!("data/image/files/listing.txt");
/// The carried bytes of the readable files, in listing order.
const CONTENT: &[u8] = include_bytes!("data/image/files/contents.bin");

/// The Sling process's `user.dir`.
pub(crate) const USER_DIRECTORY: &str = "/opt/sling";
/// The Sling process's uid and gid.
const SLING: u32 = 999;
/// Linux's `MAXSYMLINKS`.
const MAXIMUM_LINKS: usize = 40;

/// The trees the image ships with Oak: the JDK and the bundles.
const SHIPPED_TREES: [&str; 2] = ["/opt/java/openjdk", "/opt/sling/artifacts"];

/// `UTF8Reader`'s first eager failure past a file's carried bytes: a
/// four-byte sequence whose high surrogate bits exceed 0x10.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EagerFailure {
    /// The sequence's offset.
    pub(crate) offset: usize,
    /// The high surrogate bits found.
    pub(crate) bits: u32,
}

/// One entry of the listing.
#[derive(Debug)]
enum Kind {
    /// A directory and its entries' names.
    Directory(Vec<String>),
    /// A regular file: its size, where and how many of its bytes are
    /// carried (`None` when `sling` cannot read it), and the eager reader
    /// failure past them.
    File {
        size: u64,
        carried: Option<(usize, usize)>,
        eager: Option<EagerFailure>,
    },
    /// A symbolic link and its target.
    Link(String),
}

#[derive(Debug)]
struct Entry {
    kind: Kind,
    mode: u32,
    uid: u32,
    gid: u32,
}

impl Entry {
    /// The permission bits that apply to `sling`.
    fn permissions(&self) -> u32 {
        if self.uid == SLING {
            (self.mode >> 6) & 7
        } else if self.gid == SLING {
            (self.mode >> 3) & 7
        } else {
            self.mode & 7
        }
    }

    fn may_read(&self) -> bool {
        self.permissions() & 4 != 0
    }

    fn may_search(&self) -> bool {
        self.permissions() & 1 != 0
    }
}

/// The path escapes of the listing: `\s` a space, `\\` a backslash,
/// `\uXXXX` any other character.
fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(unit) = chars.next() {
        if unit != '\\' {
            out.push(unit);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('u') => {
                let code: String = chars.by_ref().take(4).collect();
                let decoded = u32::from_str_radix(&code, 16)
                    .ok()
                    .and_then(char::from_u32)
                    .unwrap_or('\u{FFFD}');
                out.push(decoded);
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// One line's entry, after its path.
fn parse_entry(fields: &[&str], content_at: &mut usize) -> Option<Entry> {
    let mode = u32::from_str_radix(fields.get(1)?, 8).ok()?;
    let uid = fields.get(2)?.parse().ok()?;
    let gid = fields.get(3)?.parse().ok()?;
    let kind = match *fields.first()? {
        "d" => Kind::Directory(Vec::new()),
        "l" => Kind::Link(unescape(fields.get(5)?)),
        _ => {
            let size = fields.get(4)?.parse().ok()?;
            let carried = match fields.get(5) {
                Some(count) => {
                    let count: usize = count.parse().ok()?;
                    let at = *content_at;
                    *content_at += count;
                    Some((at, count))
                }
                None => None,
            };
            let eager = fields.get(6).and_then(|field| {
                let (offset, bits) = field.strip_prefix('!')?.split_once(':')?;
                Some(EagerFailure {
                    offset: offset.parse().ok()?,
                    bits: u32::from_str_radix(bits, 16).ok()?,
                })
            });
            Kind::File {
                size,
                carried,
                eager,
            }
        }
    };
    Some(Entry {
        kind,
        mode,
        uid,
        gid,
    })
}

fn parse_listing() -> HashMap<String, Entry> {
    let mut entries: HashMap<String, Entry> = HashMap::new();
    let mut previous = String::new();
    let mut content_at = 0;
    let mut order = Vec::new();
    for line in LISTING.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let (Some(shared), Some(suffix)) = (fields.first(), fields.get(1)) else {
            continue;
        };
        let shared: usize = shared.parse().unwrap_or(0);
        let mut path: String = previous.chars().take(shared).collect();
        path.push_str(&unescape(suffix));
        if let Some(entry) = parse_entry(&fields[2..], &mut content_at) {
            order.push(path.clone());
            entries.insert(path.clone(), entry);
        }
        previous = path;
    }
    for path in order {
        let Some(slash) = path.rfind('/').filter(|_| path != "/") else {
            continue;
        };
        let parent = if slash == 0 { "/" } else { &path[..slash] };
        let name = path[slash + 1..].to_owned();
        if let Some(Entry {
            kind: Kind::Directory(children),
            ..
        }) = entries.get_mut(parent)
        {
            children.push(name);
        }
    }
    entries
}

fn listing() -> &'static HashMap<String, Entry> {
    static ENTRIES: OnceLock<HashMap<String, Entry>> = OnceLock::new();
    ENTRIES.get_or_init(parse_listing)
}

/// Every path the listing holds, in no order.
#[cfg(test)]
pub(crate) fn listed_paths() -> impl Iterator<Item = &'static str> {
    listing().keys().map(String::as_str)
}

/// What opening a path gives.
#[derive(Debug)]
pub(crate) enum Opened {
    /// A regular file's bytes; `complete` when they are all of it.
    File {
        /// The carried bytes.
        bytes: &'static [u8],
        /// Whether they are the whole file.
        complete: bool,
        /// The first eager `UTF8Reader` failure past them.
        eager: Option<EagerFailure>,
    },
    /// A directory's entries' names, unsorted.
    Directory(Vec<String>),
}

/// Why opening a path failed.
#[derive(Debug)]
pub(crate) enum OpenFailure {
    /// `FileNotFoundException` with this message.
    NotFound(String),
    /// What the port does not reproduce.
    Refused(String),
}

/// Whether `path` (absolute) lies in a tree the image ships.
fn is_shipped(path: &str) -> bool {
    SHIPPED_TREES.iter().any(|tree| {
        path == *tree
            || path
                .strip_prefix(tree)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Whether `path` (absolute) is a directory above a shipped tree, which a
/// walk passes through.
fn is_above_shipped(path: &str) -> bool {
    path == "/"
        || SHIPPED_TREES.iter().any(|tree| {
            tree.strip_prefix(path)
                .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// A failed lookup: the `errno` text.
enum Lookup {
    Missing,
    Denied,
    NotDirectory,
    Loop,
    Deployment(String),
}

impl Lookup {
    fn into_failure(self, file: &str) -> OpenFailure {
        let reason = match self {
            Self::Missing => "No such file or directory",
            Self::Denied => "Permission denied",
            Self::NotDirectory => "Not a directory",
            Self::Loop => "Too many levels of symbolic links",
            Self::Deployment(path) => {
                return OpenFailure::Refused(format!(
                    "{path}, on the deployment's file system rather than in the JDK or the bundles the image ships"
                ));
            }
        };
        OpenFailure::NotFound(format!("{file} ({reason})"))
    }
}

/// The parent of a resolved directory path.
fn parent_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(slash) => path[..slash].to_owned(),
    }
}

fn join(directory: &str, name: &str) -> String {
    if directory == "/" {
        format!("/{name}")
    } else {
        format!("{directory}/{name}")
    }
}

/// The kernel's path walk: every directory searched needs the search
/// permission, `..` goes to the physical parent, symbolic links are
/// followed (the last component's too).
///
/// A walk may pass through the directories above the shipped trees; any
/// other path outside them is refused as the deployment's.
fn resolve(path: &str) -> Result<String, Lookup> {
    let entries = listing();
    let start = if path.starts_with('/') {
        "/".to_owned()
    } else {
        USER_DIRECTORY.to_owned()
    };
    let mut pending: Vec<String> = path
        .split('/')
        .filter(|part| !part.is_empty())
        .rev()
        .map(str::to_owned)
        .collect();
    let mut current = start;
    let mut links = 0;
    while let Some(name) = pending.pop() {
        let directory = entries.get(&current).ok_or(Lookup::Missing)?;
        if !matches!(directory.kind, Kind::Directory(_)) {
            return Err(Lookup::NotDirectory);
        }
        if !directory.may_search() {
            return Err(Lookup::Denied);
        }
        let next = match name.as_str() {
            "." => continue,
            ".." => parent_of(&current),
            _ => join(&current, &name),
        };
        if !is_shipped(&next) && !is_above_shipped(&next) {
            return Err(Lookup::Deployment(next));
        }
        match entries.get(&next).map(|entry| &entry.kind) {
            None => return Err(Lookup::Missing),
            Some(Kind::Link(target)) => {
                links += 1;
                if links > MAXIMUM_LINKS {
                    return Err(Lookup::Loop);
                }
                if target.starts_with('/') {
                    "/".clone_into(&mut current);
                }
                pending.extend(
                    target
                        .split('/')
                        .filter(|part| !part.is_empty())
                        .rev()
                        .map(str::to_owned),
                );
            }
            Some(_) => current = next,
        }
    }
    if !is_shipped(&current) {
        return Err(Lookup::Deployment(current));
    }
    Ok(current)
}

/// A walk that reached the deployment's file system rather than a tree the
/// image ships, by its path.
#[derive(Debug)]
pub(crate) struct ContainerDependent(pub(crate) String);

/// Whether the absolute or `user.dir`-relative `path` names an entry the
/// Sling process can reach (`stat` following links): `/` always does;
/// a missing name, a denied search, a non-directory on the way or a link
/// loop does not.
pub(crate) fn exists(path: &str) -> Result<bool, ContainerDependent> {
    if path.split('/').all(str::is_empty) && path.starts_with('/') {
        return Ok(true);
    }
    match resolve(path) {
        Err(Lookup::Deployment(path)) => Err(ContainerDependent(path)),
        Ok(_) => Ok(true),
        Err(_) => Ok(false),
    }
}

/// The path the kernel's walk of the absolute or `user.dir`-relative
/// `path` reaches, links followed; a failed walk as [`open_url_file`]
/// reports it (`<path> (<errno text>)`, or the deployment's refusal).
pub(crate) fn resolve_path(path: &str) -> Result<String, OpenFailure> {
    resolve(path).map_err(|lookup| lookup.into_failure(path))
}

/// `new URL("file:" + path).openConnection().getInputStream()` for the
/// normalized `java.io.File` path `file`: a directory (`isDirectory`
/// following links) lists its entries, or fails with `exists, but is not
/// accessible` when it cannot be read; anything else is opened by
/// `FileInputStream`.
pub(crate) fn open_url_file(file: &str) -> Result<Opened, OpenFailure> {
    let resolved = resolve(file).map_err(|lookup| lookup.into_failure(file))?;
    let entry = &listing()[&resolved];
    match &entry.kind {
        Kind::Directory(children) => {
            if !entry.may_read() {
                return Err(OpenFailure::NotFound(format!(
                    "{file} exists, but is not accessible"
                )));
            }
            Ok(Opened::Directory(children.clone()))
        }
        Kind::File {
            size,
            carried,
            eager,
        } => {
            let Some((at, count)) = carried else {
                return Err(OpenFailure::NotFound(format!("{file} (Permission denied)")));
            };
            Ok(Opened::File {
                bytes: &CONTENT[*at..at + count],
                complete: u64::try_from(*count).is_ok_and(|count| count == *size),
                eager: *eager,
            })
        }
        Kind::Link(_) => Err(OpenFailure::Refused(format!("the link {resolved}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, OpenFailure, Opened, listing, open_url_file};

    #[test]
    fn the_listing_is_whole() {
        let entries = listing();
        assert_eq!(entries.len(), super::LISTING.lines().count());
        let carried: usize = entries
            .values()
            .filter_map(|entry| match entry.kind {
                Kind::File {
                    carried: Some((_, count)),
                    ..
                } => Some(count),
                _ => None,
            })
            .sum();
        assert_eq!(carried, super::CONTENT.len());
    }

    #[test]
    fn readable_files_are_those_carried() {
        for (path, entry) in listing() {
            if let Kind::File { carried, .. } = entry.kind {
                assert_eq!(carried.is_some(), entry.may_read(), "{path}");
            }
        }
    }

    #[test]
    fn shipped_files_open_as_in_the_image() {
        let message = |path: &str| match open_url_file(path) {
            Err(OpenFailure::NotFound(message)) => message,
            other => panic!("{path}: {other:?}"),
        };
        assert_eq!(
            message("/opt/java/openjdk/release/x"),
            "/opt/java/openjdk/release/x (Not a directory)"
        );
        assert_eq!(
            message("artifacts/missing.dtd"),
            "artifacts/missing.dtd (No such file or directory)"
        );
        let Ok(Opened::File { bytes, .. }) = open_url_file("/opt/java/openjdk/./release") else {
            panic!("release");
        };
        assert!(bytes.starts_with(b"IMPLEMENTOR="));
        for path in [
            "/etc/passwd",
            "missing.dtd",
            "/tmp/x",
            "/opt/java",
            "/opt/sling",
            "artifacts/../bin",
        ] {
            assert!(
                matches!(open_url_file(path), Err(OpenFailure::Refused(_))),
                "{path}"
            );
        }
    }
}
