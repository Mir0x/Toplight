//! Intègre l'icône et les informations de version dans toplight.exe.
//! C'est ce que Windows affiche dans Paramètres › Applications › Démarrage.
//! Le fichier objet COFF .rsrc est écrit à la main : aucun outil externe (rc, windres) requis.

use std::{env, fs, path::PathBuf};

include!("src/iconart.rs");

struct Res {
    ty: u32,
    id: u32,
    data: Vec<u8>,
}

const LANG: u32 = 0x040C; // français (France)

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/iconart.rs");
    if !env::var("TARGET").unwrap_or_default().contains("windows") {
        return;
    }
    let obj = PathBuf::from(env::var("OUT_DIR").unwrap()).join("notch_res.o");
    fs::write(&obj, coff(&resources())).unwrap();
    println!("cargo:rustc-link-arg-bins={}", obj.display());
}

fn resources() -> Vec<Res> {
    let sizes = [16u32, 24, 32, 48, 64, 256];
    let mut res = Vec::new();
    let mut group = vec![0u8, 0, 1, 0];
    group.extend((sizes.len() as u16).to_le_bytes());
    for (i, &s) in sizes.iter().enumerate() {
        let dib = icon_dib(s);
        group.push(if s >= 256 { 0 } else { s as u8 });
        group.push(if s >= 256 { 0 } else { s as u8 });
        group.extend([0u8, 0]);
        group.extend(1u16.to_le_bytes());
        group.extend(32u16.to_le_bytes());
        group.extend((dib.len() as u32).to_le_bytes());
        group.extend((i as u16 + 1).to_le_bytes());
        res.push(Res { ty: 3, id: i as u32 + 1, data: dib });
    }
    res.push(Res { ty: 14, id: 1, data: group });
    res.push(Res { ty: 16, id: 1, data: version() });
    res
}

fn icon_dib(s: u32) -> Vec<u8> {
    let px = notch_icon(s, (255, 255, 255), Some((0x1C, 0x1C, 0x1E)));
    let mut d = Vec::new();
    for v in [40u32, s, s * 2] {
        d.extend(v.to_le_bytes());
    }
    d.extend(1u16.to_le_bytes());
    d.extend(32u16.to_le_bytes());
    for v in [0u32, s * s * 4, 0, 0, 0, 0] {
        d.extend(v.to_le_bytes());
    }
    for y in (0..s).rev() {
        for x in 0..s {
            d.extend(px[(y * s + x) as usize].to_le_bytes());
        }
    }
    let row = ((s + 31) / 32 * 4) as usize;
    d.extend(vec![0u8; row * s as usize]);
    d
}

// ── VS_VERSIONINFO ──────────────────────────────────────────────────────────

fn pad4(b: &mut Vec<u8>) {
    while b.len() % 4 != 0 {
        b.push(0);
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(Some(0)).flat_map(|c| c.to_le_bytes()).collect()
}

fn block(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b.extend(utf16z(key));
    pad4(&mut b);
    b.extend(value);
    for c in children {
        pad4(&mut b);
        b.extend(c);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b[2..4].copy_from_slice(&value_len.to_le_bytes());
    b[4..6].copy_from_slice(&(text as u16).to_le_bytes());
    b
}

fn version() -> Vec<u8> {
    let ver = env::var("CARGO_PKG_VERSION").unwrap();
    let n: Vec<u32> = ver.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    let ms = (n[0] << 16) | n.get(1).copied().unwrap_or(0);
    let ls = n.get(2).copied().unwrap_or(0) << 16;
    let mut fixed = Vec::new();
    for v in [0xFEEF04BDu32, 0x10000, ms, ls, ms, ls, 0x3F, 0, 0x40004, 1, 0, 0, 0] {
        fixed.extend(v.to_le_bytes());
    }
    let s = |k: &str, v: &str| block(k, &utf16z(v), (v.encode_utf16().count() + 1) as u16, true, &[]);
    let table = block(
        "040C04B0",
        &[],
        0,
        true,
        &[
            s("CompanyName", "Toplight"),
            s("FileDescription", "Toplight"),
            s("FileVersion", &ver),
            s("InternalName", "toplight"),
            s("OriginalFilename", "toplight.exe"),
            s("ProductName", "Toplight"),
            s("ProductVersion", &ver),
        ],
    );
    let strings = block("StringFileInfo", &[], 0, true, &[table]);
    let translation = (LANG | (1200 << 16)).to_le_bytes();
    let var = block("Translation", &translation, 4, false, &[]);
    let vars = block("VarFileInfo", &[], 0, true, &[var]);
    block("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &[strings, vars])
}

// ── Objet COFF x64 avec une section .rsrc ───────────────────────────────────

fn coff(res: &[Res]) -> Vec<u8> {
    let mut types: Vec<u32> = res.iter().map(|r| r.ty).collect();
    types.dedup();
    let dir = |n: usize| 16 + 8 * n;

    // Disposition : racine, répertoires par type, répertoires de langue, entrées, données.
    let root_size = dir(types.len());
    let type_offsets: Vec<usize> = {
        let mut o = root_size;
        types
            .iter()
            .map(|t| {
                let at = o;
                o += dir(res.iter().filter(|r| r.ty == *t).count());
                at
            })
            .collect()
    };
    let lang_base = root_size + types.iter().map(|t| dir(res.iter().filter(|r| r.ty == *t).count())).sum::<usize>();
    let entry_base = lang_base + dir(1) * res.len();
    let mut data_off = entry_base + 16 * res.len();
    let mut data_offsets = Vec::new();
    for r in res {
        data_off = (data_off + 7) & !7;
        data_offsets.push(data_off);
        data_off += r.data.len();
    }

    let mut sec = vec![0u8; data_off];
    let put32 = |sec: &mut Vec<u8>, at: usize, v: u32| sec[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let put16 = |sec: &mut Vec<u8>, at: usize, v: u16| sec[at..at + 2].copy_from_slice(&v.to_le_bytes());

    put16(&mut sec, 14, types.len() as u16);
    for (i, t) in types.iter().enumerate() {
        put32(&mut sec, 16 + 8 * i, *t);
        put32(&mut sec, 20 + 8 * i, 0x8000_0000 | type_offsets[i] as u32);
        let items: Vec<usize> = (0..res.len()).filter(|&j| res[j].ty == *t).collect();
        let base = type_offsets[i];
        put16(&mut sec, base + 14, items.len() as u16);
        for (k, &j) in items.iter().enumerate() {
            put32(&mut sec, base + 16 + 8 * k, res[j].id);
            put32(&mut sec, base + 20 + 8 * k, 0x8000_0000 | (lang_base + dir(1) * j) as u32);
        }
    }
    let mut relocs = Vec::new();
    for (j, r) in res.iter().enumerate() {
        let l = lang_base + dir(1) * j;
        put16(&mut sec, l + 14, 1);
        put32(&mut sec, l + 16, LANG);
        put32(&mut sec, l + 20, (entry_base + 16 * j) as u32);
        let e = entry_base + 16 * j;
        put32(&mut sec, e, data_offsets[j] as u32); // corrigé en RVA par la relocation
        put32(&mut sec, e + 4, r.data.len() as u32);
        relocs.push(e as u32);
        sec[data_offsets[j]..data_offsets[j] + r.data.len()].copy_from_slice(&r.data);
    }

    let raw_ptr = 20 + 40;
    let reloc_ptr = raw_ptr + sec.len();
    let sym_ptr = reloc_ptr + 10 * relocs.len();
    let mut o = Vec::new();
    o.extend(0x8664u16.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend((sym_ptr as u32).to_le_bytes());
    o.extend(1u32.to_le_bytes());
    o.extend(0u16.to_le_bytes());
    o.extend(0u16.to_le_bytes());
    // en-tête de section
    o.extend(b".rsrc\0\0\0");
    o.extend(0u32.to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend((sec.len() as u32).to_le_bytes());
    o.extend((raw_ptr as u32).to_le_bytes());
    o.extend((reloc_ptr as u32).to_le_bytes());
    o.extend(0u32.to_le_bytes());
    o.extend((relocs.len() as u16).to_le_bytes());
    o.extend(0u16.to_le_bytes());
    o.extend(0x4000_0040u32.to_le_bytes());
    o.extend(&sec);
    for r in relocs {
        o.extend(r.to_le_bytes());
        o.extend(0u32.to_le_bytes());
        o.extend(3u16.to_le_bytes()); // IMAGE_REL_AMD64_ADDR32NB
    }
    o.extend(b".rsrc\0\0\0");
    o.extend(0u32.to_le_bytes());
    o.extend(1u16.to_le_bytes());
    o.extend(0u16.to_le_bytes());
    o.push(3);
    o.push(0);
    o.extend(4u32.to_le_bytes());
    o
}
