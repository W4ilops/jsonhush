//! Helpers shared by the integration tests.
#![allow(dead_code)]

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Output};

/// A directory builder that, where the platform has modes, allows only the owner.
#[cfg(unix)]
fn private_builder() -> fs::DirBuilder {
    let mut builder = fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
}

#[cfg(not(unix))]
fn private_builder() -> fs::DirBuilder {
    fs::DirBuilder::new()
}

/// A private directory that this test created and removes when dropped.
///
/// The directory is made with `create_dir`, which fails if anything already
/// has that name, so a leftover or foreign entry is never reused or deleted:
/// the next numbered name is tried instead.
pub struct Scratch {
    path: PathBuf,
}

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        Scratch::in_dir(&std::env::temp_dir(), name)
    }

    pub fn in_dir(base: &Path, name: &str) -> Scratch {
        for attempt in 0..1000 {
            let path = base.join(Scratch::candidate(name, attempt));
            match private_builder().create(&path) {
                Ok(()) => return Scratch { path },
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create a scratch directory: {e}"),
            }
        }
        panic!("every scratch directory name is taken");
    }

    pub fn candidate(name: &str, attempt: u32) -> String {
        format!("jsonhush-test-{}-{name}-{attempt}", std::process::id())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Write `input` to the stdin of `child`, then collect its output.
///
/// The child must have been spawned with piped stdin. The input is written
/// from a thread because the child may exit before reading it all, or fill its
/// output pipe while the rest is still unwritten; a write error is ignored for
/// the same reason, and the caller checks the exit status and output instead.
pub fn feed(mut child: Child, input: &[u8]) -> Output {
    let mut stdin = child.stdin.take().expect("the child's stdin is piped");
    let data = input.to_vec();
    let feeder = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let out = child.wait_with_output().unwrap();
    feeder.join().unwrap();
    out
}
