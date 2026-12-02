//! The open-world road graph: `<media>/OpenWorld/Brio/Freeroam/Brio_00.nav` (`WVAN` file),
//! a port of `tools/fh6-extract/decode_nav.py`. See `docs/game-data/fh6-map-tooling.md`.
//!
//! Layout (little-endian): `0x00` `"WVAN"`; `u32[14]` at `0x58` of which `[0]` = node count `N`,
//! `[1]` = road count `NR`, `[2]` = node-index list length `NA`. Nodes: `N × 48 B` at `0x90`
//! (`f32 pos[3]` = x, **y = height**, z; `f32 up[3]`; `u16` at +24 = the stable node id, unique;
//! then 20 B we ignore). Road table at `0x90 + 48N`: `NR-1` records of 24 B
//! `{u32 count, u32 flags, u64 end, u64}` then a **last record of 8 B `{u32 count, u32 flags}`
//! (installs before 2026-11-30) or 16 B (the same plus a zero `u64`, after that update)**; class =
//! `flags & 0xffff` (4/5/6/7/8), `hi = flags >> 16`. Right after it `u64[NA]` node indices; road
//! `r` takes the next `count_r` of them. Which of the two layouts a file has is not in its
//! header: [`Nav::parse`] cuts the list at both starts and takes the one whose roads do not jump
//! (see there). Never key on the SHA-1 or the file size.
//!
//! Roads are split into polylines wherever two consecutive nodes are more than 60 m apart
//! (3D distance: those are jump links, not road); pieces with fewer than 2 nodes are dropped.
//! Reference numbers (install of 2026-12, after the 2026-11-30 update): 38 611 nodes, 1 541
//! roads -> 1 553 polylines, 39 525 unique edges, 0 orphans; the 2026-10 install had 38 473
//! nodes, 1 532 roads -> 1 544 polylines, 39 383 edges, 0 orphans, SHA-1 `a88c69f4...4202`
//! (same node ids, see `docs/game-data/fh6-map-tooling.md`).
//!
//! The file is 3.4 MB; [`Nav::load`] takes ~20 ms, so it may run anywhere but the UI frame loop.

use std::collections::HashSet;
use std::path::Path;

use sha1::{Digest, Sha1};

use super::install::ci;

/// File name in the install and in the road-type file's `nav.file`.
pub const NAV_FILE: &str = "Brio_00.nav";
/// Two consecutive road nodes further apart than this (m, 3D) are not one polyline.
pub const SPLIT_M: f32 = 60.0;

/// One polyline vertex.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavVert {
    /// Stable node id (the `u16` at +24 of the node record); what road-type files refer to.
    pub id: u32,
    pub x: f32,
    pub z: f32,
    /// Height (the nav file's `y`).
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct Nav {
    /// SHA-1 (lower-case hex) of the whole file: identifies the nav version.
    pub sha1: String,
    /// Number of nodes in the file.
    pub nodes: usize,
    /// Road polylines in file order (the editor's edge order derives from this).
    pub polys: Vec<Vec<NavVert>>,
    /// Road class per polyline (`flags & 0xffff`).
    pub cls: Vec<u16>,
    /// `flags >> 16` per polyline.
    pub hi: Vec<u16>,
    /// Nodes that appear in no polyline: `(id, x, z)`.
    pub orphans: Vec<(u32, f32, f32)>,
}

impl Nav {
    /// Read `OpenWorld/Brio/Freeroam/Brio_00.nav` under `media` and parse it.
    pub fn load(media: &Path) -> Result<Nav, String> {
        let path = ci(media, &format!("OpenWorld/Brio/Freeroam/{NAV_FILE}"))
            .filter(|p| p.is_file())
            .ok_or_else(|| format!("no {NAV_FILE} in the install"))?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&bytes)
    }

    /// Parse the bytes of a `.nav` file.
    pub fn parse(d: &[u8]) -> Result<Nav, String> {
        if d.len() < 0x90 || &d[0..4] != b"WVAN" {
            return Err("not a WVAN nav file".into());
        }
        let u32at = |o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        let f32at = |o: usize| f32::from_bits(u32at(o));
        let (n, nr, na) = (u32at(0x58) as usize, u32at(0x5c) as usize, u32at(0x60) as usize);
        let nodes_off = 0x90;
        let rt_off = nodes_off + 48 * n;
        if nr == 0 || n > 10_000_000 || nr > 10_000_000 || na > 100_000_000 {
            return Err("implausible nav header".into());
        }
        let pos = |i: usize| (f32at(nodes_off + 48 * i), f32at(nodes_off + 48 * i + 4), f32at(nodes_off + 48 * i + 8)); // x, y (height), z
        let nid = |i: usize| u16::from_le_bytes([d[nodes_off + 48 * i + 24], d[nodes_off + 48 * i + 25]]) as u32;
        let mut ids = HashSet::with_capacity(n);
        if !(0..n).all(|i| ids.insert(nid(i))) {
            return Err("duplicate node ids".into());
        }
        let (cnt, flags): (Vec<usize>, Vec<u32>) = (0..nr).map(|r| (u32at(rt_off + r * 24) as usize, u32at(rt_off + r * 24 + 4))).unzip();
        if cnt.iter().sum::<usize>() != na {
            return Err("road table does not sum to the node list".into());
        }
        let dist = |i: usize, j: usize| {
            let (a, b) = (pos(i), pos(j));
            ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2) + (a.2 - b.2).powi(2)).sqrt()
        };
        // Where the node-index list starts: right after the last road record, which is 8 B long
        // (installs before the 2026-11-30 game update) or 16 B (after it). Cut into the roads at
        // each candidate, the right list barely jumps (> SPLIT_M); a list one slot off starts
        // every road with the previous road's last node, a jump at the start of nearly every road.
        let table_end = rt_off + (nr - 1) * 24;
        let mut best: Option<(usize, Vec<usize>)> = None;
        let mut first_err = None;
        for gap in [8, 16] {
            let a_off = table_end + gap;
            if d.len() < a_off + 8 * na {
                first_err.get_or_insert("nav file truncated".to_string());
                continue;
            }
            let idx: Vec<usize> = (0..na).map(|k| u64::from_le_bytes(d[a_off + 8 * k..][..8].try_into().unwrap()) as usize).collect();
            if let Some(i) = idx.iter().find(|&&i| i >= n) {
                first_err.get_or_insert(format!("road node index {i} out of range"));
                continue;
            }
            let (mut jumps, mut s) = (0, 0);
            for &c in &cnt {
                jumps += idx[s..s + c].windows(2).filter(|w| dist(w[0], w[1]) > SPLIT_M).count();
                s += c;
            }
            if best.as_ref().is_none_or(|b| jumps < b.0) {
                best = Some((jumps, idx));
            }
        }
        let (jumps, idx) = best.ok_or_else(|| first_err.unwrap_or_default())?;
        if jumps * 2 > nr {
            return Err(format!("the road node list fits no known nav layout ({jumps} jumps over {nr} roads)"));
        }
        let mut polys: Vec<Vec<NavVert>> = Vec::new();
        let (mut cls, mut hi) = (Vec::new(), Vec::new());
        let mut used = vec![false; n];
        let mut s = 0;
        for (&c, &f) in cnt.iter().zip(&flags) {
            let road = &idx[s..s + c];
            s += c;
            let mut flush = |cur: &mut Vec<usize>| {
                if cur.len() > 1 {
                    polys.push(
                        cur.iter()
                            .map(|&i| {
                                used[i] = true;
                                let (x, y, z) = pos(i);
                                NavVert { id: nid(i), x, z, y }
                            })
                            .collect(),
                    );
                    cls.push((f & 0xffff) as u16);
                    hi.push((f >> 16) as u16);
                }
                cur.clear();
            };
            let Some(&first) = road.first() else { continue };
            let mut cur = vec![first];
            for w in road.windows(2) {
                if dist(w[0], w[1]) > SPLIT_M {
                    flush(&mut cur);
                }
                cur.push(w[1]);
            }
            flush(&mut cur);
        }
        let orphans = (0..n)
            .filter(|&i| !used[i])
            .map(|i| {
                let (x, _, z) = pos(i);
                (nid(i), x, z)
            })
            .collect();
        let sha1 = Sha1::digest(d).iter().map(|b| format!("{b:02x}")).collect();
        Ok(Nav { sha1, nodes: n, polys, cls, hi, orphans })
    }

    /// Unique undirected edges `(min id, max id)` of the polylines, in first-seen order. This
    /// order is the editor's edge order and the order of `types` in the project road-type file.
    pub fn edges(&self) -> Vec<(u32, u32)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for p in &self.polys {
            for w in p.windows(2) {
                let e = (w[0].id.min(w[1].id), w[0].id.max(w[1].id));
                if seen.insert(e) {
                    out.push(e);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamedata::install::find_media;

    /// A synthetic nav, 13 nodes (ids 10..=22), 4 roads far apart (road k at x = 1000 k, 10 m
    /// between nodes): road 0 = nodes 0-1-2-3 (class 5, hi 7), road 1 = 4-5-6 (class 6), road 2
    /// = 7-8-9 with node 9 moved 90 m on (a jump: pieces 7-8 and 9, the latter dropped), road 3
    /// = 10-11 (class 4); node 12 is in no road. `last_record` is the length of the last road
    /// record: 8 (installs before 2026-11-30) or 16 (after). `shift` rotates the node list one
    /// slot (a list start that does not fit the file).
    fn synthetic(last_record: usize, shift: bool) -> Vec<u8> {
        let (n, nr, na) = (13usize, 4usize, 12usize);
        let rt_off = 0x90 + 48 * n;
        let a_off = rt_off + (nr - 1) * 24 + last_record;
        let mut d = vec![0u8; a_off + 8 * na];
        d[0..4].copy_from_slice(b"WVAN");
        for (k, v) in [n as u32, nr as u32, na as u32].into_iter().enumerate() {
            d[0x58 + 4 * k..][..4].copy_from_slice(&v.to_le_bytes());
        }
        let x = |i: usize| match i {
            0..=3 => 10.0 * i as f32,
            4..=6 => 1000.0 + 10.0 * (i - 4) as f32,
            7 | 8 => 2000.0 + 10.0 * (i - 7) as f32,
            9 => 2100.0,
            10 | 11 => 3000.0 + 10.0 * (i - 10) as f32,
            _ => 9000.0,
        };
        for i in 0..n {
            let o = 0x90 + 48 * i;
            for (k, v) in [x(i), 1.0 + i as f32, 0.0].into_iter().enumerate() {
                d[o + 4 * k..][..4].copy_from_slice(&v.to_le_bytes());
            }
            d[o + 24..][..2].copy_from_slice(&(10 + i as u16).to_le_bytes());
        }
        // 24 B records {count, flags, ...}; the last one is shorter
        for (r, (count, flags)) in [(4u32, 5u32 | 7 << 16), (3, 6), (3, 5), (2, 4)].into_iter().enumerate() {
            let o = rt_off + 24 * r;
            d[o..][..4].copy_from_slice(&count.to_le_bytes());
            d[o + 4..][..4].copy_from_slice(&flags.to_le_bytes());
        }
        let mut list: Vec<u64> = (0..=11).collect();
        if shift {
            list.rotate_right(1);
        }
        for (k, i) in list.into_iter().enumerate() {
            d[a_off + 8 * k..][..8].copy_from_slice(&i.to_le_bytes());
        }
        d
    }

    fn check_synthetic(nav: &Nav) {
        assert_eq!(nav.nodes, 13);
        let ids: Vec<Vec<u32>> = nav.polys.iter().map(|p| p.iter().map(|v| v.id).collect()).collect();
        assert_eq!(ids, vec![vec![10, 11, 12, 13], vec![14, 15, 16], vec![17, 18], vec![20, 21]]);
        assert_eq!((nav.cls.clone(), nav.hi.clone()), (vec![5, 6, 5, 4], vec![7, 0, 0, 0]));
        assert_eq!(nav.polys[0][1], NavVert { id: 11, x: 10.0, z: 0.0, y: 2.0 });
        assert_eq!(nav.edges().len(), 3 + 2 + 1 + 1);
        // node 9 (the jump piece dropped) and 12 are in no kept polyline
        assert_eq!(nav.orphans.iter().map(|o| o.0).collect::<Vec<_>>(), vec![19, 22]);
        assert_eq!(nav.sha1.len(), 40);
    }

    #[test]
    fn synthetic_nav_splits_and_orphans() {
        check_synthetic(&Nav::parse(&synthetic(8, false)).unwrap());
    }

    /// The 2026-11-30 layout: the last road record is 8 B longer, the node list starts later.
    /// Both layouts give the same network (the old one must stay readable for installs that did
    /// not update).
    #[test]
    fn nav_with_the_longer_last_record() {
        let (old, new) = (Nav::parse(&synthetic(8, false)).unwrap(), Nav::parse(&synthetic(16, false)).unwrap());
        check_synthetic(&new);
        assert_ne!(old.sha1, new.sha1);
        assert_eq!(old.polys, new.polys);
    }

    #[test]
    fn nav_with_a_list_that_fits_neither_layout_is_refused() {
        for last_record in [8, 16] {
            let e = Nav::parse(&synthetic(last_record, true)).unwrap_err();
            assert!(e.contains("no known nav layout"), "{e}");
        }
    }

    #[test]
    fn malformed_nav_is_err() {
        assert!(Nav::parse(b"WVAN").is_err());
        assert!(Nav::parse(&[0u8; 0x100]).is_err());
        for last_record in [8, 16] {
            let mut d = synthetic(last_record, false);
            d.truncate(d.len() - 8);
            assert!(Nav::parse(&d).is_err());
            let mut d = synthetic(last_record, false);
            d[0x90 + 48 * 3 + 24..][..2].copy_from_slice(&10u16.to_le_bytes()); // duplicate id
            assert!(Nav::parse(&d).is_err());
        }
    }

    /// Reference numbers of the real nav file (install of 2026-12, after the 2026-11-30 update;
    /// the 2026-10 numbers were sha1 `a88c69f4...`, 38 473 nodes, 1 544 polylines, 39 383 edges,
    /// classes 4:194 5:1091 6:257 8:2, no orphans; the update added 138 nodes, 9 polylines
    /// (class 5:1 6:7 7:1) and 142 edges and renumbered nothing).
    #[test]
    fn real_install_nav_reference() {
        let Some(media) = find_media(None) else {
            eprintln!("SKIP real_install_nav_reference: FH6 install not found");
            return;
        };
        let nav = Nav::load(&media).expect("nav");
        assert_eq!(nav.sha1, "39890567b3553dcc8aa7deb7f13cbc4691e4fc4e");
        assert_eq!(nav.nodes, 38611);
        assert_eq!(nav.polys.len(), 1553); // 1541 roads + jump splits
        assert_eq!(nav.edges().len(), 39525);
        assert!(nav.orphans.is_empty());
        let mut hist = std::collections::BTreeMap::new();
        for c in &nav.cls {
            *hist.entry(*c).or_insert(0usize) += 1;
        }
        assert_eq!(hist, [(4u16, 194usize), (5, 1092), (6, 264), (7, 1), (8, 2)].into_iter().collect());
        let p0 = &nav.polys[0];
        assert_eq!(p0.iter().take(7).map(|v| v.id).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6, 7]);
        assert!((p0[0].x - 3097.3).abs() < 0.05 && (p0[0].z - 586.6).abs() < 0.05, "{:?}", p0[0]);
        assert!((p0[0].y - 150.96).abs() < 0.05, "{:?}", p0[0]);
    }
}
