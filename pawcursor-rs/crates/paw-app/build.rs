//! Embed the application icon and mandatory PerMonitorV2 + Common Controls v6 manifest.
//! MSVC merges the icon .res with /MANIFEST:EMBED. MinGW uses windres when available,
//! otherwise we emit the same resource tree as a standalone x86_64 COFF section.

use std::fs;
use std::path::Path;

const ICON: &str = "../../../assets/icons/icon.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;
const EN_US: u16 = 0x0409;

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

/// Convert each ICO directory entry to a GRPICONDIRENTRY. The last field changes
/// from a 32-bit file offset to the 16-bit ID of the corresponding RT_ICON.
fn split_icon(ico: &[u8]) -> (Vec<u8>, Vec<&[u8]>) {
    assert!(ico.len() >= 6 && ico[..4] == [0, 0, 1, 0], "Invalid {ICON}");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let end = 6 + count * 16;
    assert!(count > 0 && end <= ico.len(), "Invalid {ICON} directory");
    let mut group = ico[..6].to_vec();
    let mut images = Vec::with_capacity(count);
    for entry in ico[6..end].chunks_exact(16) {
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        assert!(offset >= end && size > 0, "Invalid {ICON} entry");
        images.push(
            ico.get(offset..)
                .and_then(|data| data.get(..size))
                .expect("Truncated ICO image"),
        );
        group.extend_from_slice(&entry[..12]);
        push_u16(&mut group, images.len() as u16);
    }
    (group, images)
}

/// Resource types in ascending order, with one-based IDs within each type.
type Resources<'a> = &'a [(u16, &'a [&'a [u8]])];

/// MSVC accepts a Win32 .res directly. No SDK path lookup or rc.exe is required.
fn build_icon_res(resources: Resources<'_>) -> Vec<u8> {
    // A null record marks the file as Win32, followed by DWORD-aligned records.
    let mut res = Vec::new();
    let mut record = |kind, id, data: &[u8]| {
        push_u32(&mut res, data.len() as u32);
        push_u32(&mut res, 32); // header size with numeric type and name
        push_u16(&mut res, 0xffff);
        push_u16(&mut res, kind);
        push_u16(&mut res, 0xffff);
        push_u16(&mut res, id);
        push_u32(&mut res, 0); // DataVersion
        push_u16(&mut res, if kind == 0 { 0 } else { 0x1030 }); // MOVEABLE | PURE | DISCARDABLE
        push_u16(&mut res, if kind == 0 { 0 } else { EN_US });
        push_u32(&mut res, 0); // Version
        push_u32(&mut res, 0); // Characteristics
        res.extend_from_slice(data);
        res.resize(res.len().next_multiple_of(4), 0);
    };
    record(0, 0, &[]);
    for &(kind, entries) in resources {
        for (index, data) in entries.iter().enumerate() {
            record(kind, (index + 1) as u16, data);
        }
    }
    res
}

fn directory(section: &mut Vec<u8>, count: usize) {
    section.extend_from_slice(&[0; 14]); // no named entries
    push_u16(section, count as u16);
}

/// Emit IMAGE_RESOURCE_DIRECTORY levels (type, ID, language), then one
/// IMAGE_RESOURCE_DATA_ENTRY with a section-relative relocation per payload.
fn build_x64_coff_object(resources: Resources<'_>) -> Vec<u8> {
    const SUBDIR: u32 = 0x8000_0000;
    let count: usize = resources.iter().map(|(_, entries)| entries.len()).sum();
    let mut ids = 16 + 8 * resources.len();
    let mut languages = ids + 16 * resources.len() + 8 * count;
    let data_entries = languages + 24 * count;
    let mut payload = data_entries + 16 * count;
    let mut rsrc = Vec::new();

    directory(&mut rsrc, resources.len());
    for &(kind, entries) in resources {
        push_u32(&mut rsrc, kind.into());
        push_u32(&mut rsrc, SUBDIR | ids as u32);
        ids += 16 + 8 * entries.len();
    }
    for &(_, entries) in resources {
        directory(&mut rsrc, entries.len());
        for id in 1..=entries.len() {
            push_u32(&mut rsrc, id as u32);
            push_u32(&mut rsrc, SUBDIR | languages as u32);
            languages += 24;
        }
    }
    for i in 0..count {
        directory(&mut rsrc, 1);
        push_u32(&mut rsrc, EN_US.into());
        push_u32(&mut rsrc, (data_entries + 16 * i) as u32);
    }
    assert_eq!(rsrc.len(), data_entries);
    for &(kind, entries) in resources {
        for data in entries {
            push_u32(&mut rsrc, payload as u32);
            push_u32(&mut rsrc, data.len() as u32);
            push_u32(&mut rsrc, if kind == RT_MANIFEST { 65001 } else { 0 });
            push_u32(&mut rsrc, 0);
            payload += data.len().next_multiple_of(4);
        }
    }
    assert_eq!(rsrc.len(), data_entries + 16 * count);
    for &(_, entries) in resources {
        for data in entries {
            rsrc.extend_from_slice(data);
            rsrc.resize(rsrc.len().next_multiple_of(4), 0);
        }
    }
    assert_eq!(rsrc.len(), payload);

    // COFF layout:
    //   0x00 (20B): IMAGE_FILE_HEADER
    //   0x14 (40B): IMAGE_SECTION_HEADER (.rsrc)
    //   0x3C:       .rsrc raw data
    //   reloc_off:  IMAGE_RELOCATION (10B) per data entry -> symbol 0 (.rsrc)
    //   sym_off:    1 IMAGE_SYMBOL (18B) for `.rsrc` + 4B empty string table
    let raw_data_ptr = 20u32 + 40u32;
    let reloc_ptr = raw_data_ptr + rsrc.len() as u32;
    let sym_ptr = reloc_ptr + 10 * count as u32;

    let mut obj = Vec::with_capacity(sym_ptr as usize + 22);

    // IMAGE_FILE_HEADER (20 bytes)
    push_u16(&mut obj, 0x8664); // IMAGE_FILE_MACHINE_AMD64
    push_u16(&mut obj, 1); // NumberOfSections
    push_u32(&mut obj, 0); // TimeDateStamp (deterministic)
    push_u32(&mut obj, sym_ptr); // PointerToSymbolTable
    push_u32(&mut obj, 1); // NumberOfSymbols
    push_u16(&mut obj, 0); // SizeOfOptionalHeader
    push_u16(&mut obj, 0); // Characteristics

    // IMAGE_SECTION_HEADER (40 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0");
    push_u32(&mut obj, 0); // VirtualSize
    push_u32(&mut obj, 0); // VirtualAddress
    push_u32(&mut obj, rsrc.len() as u32); // SizeOfRawData
    push_u32(&mut obj, raw_data_ptr); // PointerToRawData
    push_u32(&mut obj, reloc_ptr); // PointerToRelocations
    push_u32(&mut obj, 0); // PointerToLinenumbers
    push_u16(
        &mut obj,
        count.try_into().expect("Too many COFF relocations"),
    );
    push_u16(&mut obj, 0); // NumberOfLinenumbers
                           // IMAGE_SCN_CNT_INITIALIZED_DATA (0x40) | IMAGE_SCN_ALIGN_4BYTES (0x300000) | IMAGE_SCN_MEM_READ (0x40000000)
    push_u32(&mut obj, 0x4030_0040);

    // .rsrc raw data
    assert_eq!(obj.len(), raw_data_ptr as usize);
    obj.extend_from_slice(&rsrc);

    // IMAGE_RELOCATION (10 bytes): relocate OffsetToData field inside `.rsrc` as IMAGE_REL_AMD64_ADDR32NB (3)
    assert_eq!(obj.len(), reloc_ptr as usize);
    for i in 0..count {
        push_u32(&mut obj, (data_entries + 16 * i) as u32);
        push_u32(&mut obj, 0); // SymbolTableIndex (`.rsrc`)
        push_u16(&mut obj, 3); // IMAGE_REL_AMD64_ADDR32NB
    }

    // IMAGE_SYMBOL (18 bytes) for `.rsrc` section symbol
    assert_eq!(obj.len(), sym_ptr as usize);
    obj.extend_from_slice(b".rsrc\0\0\0");
    push_u32(&mut obj, 0); // Value
    push_u16(&mut obj, 1); // SectionNumber (1-based)
    push_u16(&mut obj, 0); // Type
    obj.push(3); // IMAGE_SYM_CLASS_STATIC
    obj.push(0); // NumberOfAuxSymbols

    // Empty COFF string table (4-byte length = 4)
    push_u32(&mut obj, 4);
    obj
}

fn verify_manifest_object(obj: &[u8], expected_manifest: &[u8]) {
    assert!(obj.len() > 140, "COFF manifest object truncated");
    assert_eq!(
        u16::from_le_bytes([obj[0], obj[1]]),
        0x8664,
        "Expected AMD64 COFF machine"
    );
    assert_eq!(&obj[20..25], b".rsrc", "Expected .rsrc section");
    // Verify RT_MANIFEST (24) directory entry and embedded manifest bytes
    assert!(
        obj.windows(expected_manifest.len())
            .any(|w| w == expected_manifest),
        "Embedded COFF object missing pawcursor.manifest payload"
    );
}

fn main() {
    println!("cargo:rerun-if-changed=pawcursor.manifest");
    println!("cargo:rerun-if-changed=pawcursor.rc");
    println!("cargo:rerun-if-changed={ICON}");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR missing");
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR missing");
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let rc_path = format!("{manifest_dir}/pawcursor.rc");
    let manifest_path = format!("{manifest_dir}/pawcursor.manifest");

    // Mandatory manifest integrity check before linking on EVERY Windows target (P0-R2-01!)
    let manifest_bytes = fs::read(&manifest_path)
        .unwrap_or_else(|e| panic!("Mandatory Windows manifest missing at {manifest_path}: {e}"));
    let manifest_str =
        std::str::from_utf8(&manifest_bytes).expect("pawcursor.manifest must be valid UTF-8 XML");
    assert!(
        manifest_str.contains("PerMonitorV2"),
        "pawcursor.manifest must declare PerMonitorV2 DPI awareness"
    );
    assert!(
        manifest_str.contains("Microsoft.Windows.Common-Controls")
            && manifest_str.contains("6.0.0.0"),
        "pawcursor.manifest must declare Common Controls v6.0.0.0"
    );

    let ico = fs::read(Path::new(&manifest_dir).join(ICON)).expect("Missing application icon");
    let (group, images) = split_icon(&ico);
    let icon_images = (RT_ICON, images.as_slice());
    let icon_group = (RT_GROUP_ICON, &[group.as_slice()][..]);
    if target_env == "msvc" {
        let res = format!("{out_dir}/app_icon.res");
        fs::write(&res, build_icon_res(&[icon_images, icon_group]))
            .expect("Cannot write icon resources");
        println!("cargo:rustc-link-arg={res}");
        // Native MSVC linker manifest embedding (built into link.exe)
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{manifest_path}");
    } else {
        // GNU/MinGW target: use windres if available, else synthesize & verify pure-Rust COFF .rsrc object!
        let res_obj = format!("{out_dir}/pawcursor_manifest.o");
        let mut compiled_via_windres = false;
        for tool in ["x86_64-w64-mingw32-windres", "windres"] {
            if let Ok(status) = std::process::Command::new(tool)
                .current_dir(&manifest_dir)
                .args(["-i", &rc_path, "-o", &res_obj, "-O", "coff"])
                .status()
            {
                if status.success() && Path::new(&res_obj).exists() {
                    compiled_via_windres = true;
                    break;
                }
            }
        }
        if !compiled_via_windres {
            let coff = build_x64_coff_object(&[
                icon_images,
                icon_group,
                (RT_MANIFEST, &[&manifest_bytes]),
            ]);
            verify_manifest_object(&coff, &manifest_bytes);
            fs::write(&res_obj, &coff).unwrap_or_else(|e| {
                panic!("Failed to write mandatory COFF manifest object {res_obj}: {e}")
            });
        }
        let written = fs::read(&res_obj).unwrap_or_else(|e| {
            panic!("Mandatory Windows manifest object unreadable at {res_obj}: {e}")
        });
        verify_manifest_object(&written, &manifest_bytes);
        for image in images {
            assert!(
                written.windows(image.len()).any(|bytes| bytes == image),
                "Missing icon payload in Windows object"
            );
        }
        println!("cargo:rustc-link-arg={res_obj}");
    }
}
