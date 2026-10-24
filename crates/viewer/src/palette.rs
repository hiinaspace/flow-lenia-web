//! Saved palettes: a directory per palette holding `palette.json` (one entry
//! per culture: name, model, rule, settings, emitters) and one `<i>.bin` per
//! culture with its state as length-prefixed little-endian f32 arrays (mass,
//! P, painted field as (x, y) pairs, sinks, mutation-rate field; an empty
//! last array means no mutation field).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sim::{Config, Forces, Mutation, RenderMode, Rule, Snapshot};

#[derive(Serialize, Deserialize)]
pub struct SavedPalette {
    pub cultures: Vec<SavedCulture>,
}

#[derive(Serialize, Deserialize)]
pub struct SavedCulture {
    pub name: String,
    pub n: u32,
    pub steps_per_frame: u32,
    pub multispecies: bool,
    pub rule: Rule,
    pub rule_label: String,
    pub rule_seed: u64,
    pub seed: u64,
    pub config: Config,
    pub forces: Forces,
    pub mutation: Mutation,
    pub render_mode: RenderMode,
    pub color_scale: f32,
    #[serde(default)]
    pub emitters: Vec<SavedEmitter>,
    /// Particle transport resample interval, if on.
    #[serde(default)]
    pub particles: Option<u32>,
}

/// An emitter, with its source culture as an index into the palette.
#[derive(Serialize, Deserialize)]
pub struct SavedEmitter {
    pub from: usize,
    pub from_x: f32,
    pub from_y: f32,
    pub x: f32,
    pub y: f32,
    pub spread: f32,
    pub side: usize,
    pub every: u32,
    pub mass: bool,
    pub rules: bool,
}

/// Where palettes live: `$XDG_DATA_HOME/flow-lenia/palettes`, else
/// `~/.local/share/flow-lenia/palettes`.
pub fn root() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("flow-lenia").join("palettes")
}

/// Saved palette names, sorted.
pub fn list() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("palette.json").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// Keeps a palette name to one safe path component.
pub fn clean_name(name: &str) -> String {
    let s: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "palette".into() } else { s }
}

pub fn save(name: &str, palette: &SavedPalette, states: &[Snapshot]) -> Result<PathBuf, String> {
    let dir = root().join(clean_name(name));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let json = serde_json::to_string_pretty(palette).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("palette.json"), json).map_err(|e| e.to_string())?;
    for (i, s) in states.iter().enumerate() {
        let field: Vec<f32> = s.field.iter().flatten().copied().collect();
        let mutation = s.mutation_field.as_deref().unwrap_or(&[]);
        write_arrays(
            &dir.join(format!("{i}.bin")),
            &[&s.mass, &s.p, &field, &s.sink, mutation],
        )
        .map_err(|e| format!("culture {i}: {e}"))?;
    }
    Ok(dir)
}

pub fn load(name: &str) -> Result<(SavedPalette, Vec<Snapshot>), String> {
    let dir = root().join(clean_name(name));
    let json = std::fs::read_to_string(dir.join("palette.json"))
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let palette: SavedPalette = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    let mut states = Vec::new();
    for (i, c) in palette.cultures.iter().enumerate() {
        let mut a =
            read_arrays(&dir.join(format!("{i}.bin"))).map_err(|e| format!("culture {i}: {e}"))?;
        if a.len() != 5 {
            return Err(format!("culture {i}: expected 5 arrays, found {}", a.len()));
        }
        let mutation = a.pop().unwrap();
        let sink = a.pop().unwrap();
        let field = a.pop().unwrap();
        let p = a.pop().unwrap();
        let mass = a.pop().unwrap();
        states.push(Snapshot {
            n: c.n,
            mass,
            p,
            field: field.as_chunks::<2>().0.to_vec(),
            sink,
            mutation_field: (!mutation.is_empty()).then_some(mutation),
        });
    }
    Ok((palette, states))
}

fn write_arrays(path: &Path, arrays: &[&[f32]]) -> std::io::Result<()> {
    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    for a in arrays {
        out.write_all(&(a.len() as u64).to_le_bytes())?;
        for v in *a {
            out.write_all(&v.to_le_bytes())?;
        }
    }
    out.flush()
}

fn read_arrays(path: &Path) -> std::io::Result<Vec<Vec<f32>>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut bytes)?;
    let mut out = Vec::new();
    let mut at = 0;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "truncated state file");
    while at < bytes.len() {
        let len = u64::from_le_bytes(bytes.get(at..at + 8).ok_or_else(bad)?.try_into().unwrap());
        at += 8;
        let end = at + len as usize * 4;
        let body = bytes.get(at..end).ok_or_else(bad)?;
        out.push(
            body.as_chunks::<4>()
                .0
                .iter()
                .map(|&c| f32::from_le_bytes(c))
                .collect(),
        );
        at = end;
    }
    Ok(out)
}
