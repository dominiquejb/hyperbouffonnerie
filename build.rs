//! Packs the icon and manifest into a Windows resource (.res) file for the linker.
//! Done by hand because the format is tiny and this avoids needing extra tools.

use std::{env, fs, path::Path};

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for v in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(v.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes()); // data version
    out.extend(0x1030u16.to_le_bytes()); // memory flags
    out.extend(0x0409u16.to_le_bytes()); // language
    out.extend([0; 8]); // version, characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    let ico = fs::read("assets/icon.ico").unwrap();
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    let first = res.len() - 32;
    res[first + 16..first + 32].fill(0); // the leading marker entry is all zeros

    // An .ico file is a directory plus images; a resource stores them separately,
    // with each directory entry's file offset replaced by an image id.
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let e = &ico[6 + i as usize * 16..][..16];
        let size = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
        resource(&mut res, RT_ICON, i + 1, &ico[offset..offset + size]);
        group.extend(&e[..12]);
        group.extend((i + 1).to_le_bytes());
    }
    resource(&mut res, RT_GROUP_ICON, 1, &group);
    resource(&mut res, RT_MANIFEST, 1, &fs::read("assets/app.manifest").unwrap());

    let path = Path::new(&env::var("OUT_DIR").unwrap()).join("app.res");
    fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}
