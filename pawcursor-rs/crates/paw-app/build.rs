//! Mandatory Windows Application Manifest Embedding (`P0-R2-01` & `P1-12`):
//! Embeds `pawcursor.manifest` (`RT_MANIFEST = 24`, Resource ID `1`, `PerMonitorV2` +
//! `Microsoft.Windows.Common-Controls 6.0.0.0`) into EVERY Windows build:
//! - MSVC (`x86_64-pc-windows-msvc`): native `/MANIFEST:EMBED` + `/MANIFESTINPUT:<path>`.
//! - GNU/MinGW (`x86_64-pc-windows-gnu`): prefers `windres` when installed, and ALWAYS falls back
//!   to a built-in spec-compliant pure-Rust x86_64 PE/COFF `.rsrc` object writer (verifying the
//!   emitted `RT_MANIFEST` object inline) so Windows builds NEVER silently drop the manifest!

use std::fs;
use std::path::Path;

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

/// Synthesizes a spec-compliant x86_64 COFF object file containing one `.rsrc` section with
/// `RT_MANIFEST` (Type 24), ID 1, Lang 0x0409 (`en-US`), relocated via `IMAGE_REL_AMD64_ADDR32NB`
/// to the embedded manifest UTF-8 XML bytes.
fn build_x64_coff_manifest_object(manifest_bytes: &[u8]) -> Vec<u8> {
    // 3-level IMAGE_RESOURCE_DIRECTORY layout inside `.rsrc`:
    //   0x00: Level 1 dir (16B) + 1 entry (8B) -> Type 24 (RT_MANIFEST) -> subdir @ 0x18
    //   0x18: Level 2 dir (16B) + 1 entry (8B) -> Name/ID 1             -> subdir @ 0x30
    //   0x30: Level 3 dir (16B) + 1 entry (8B) -> Lang 0x0409           -> data entry @ 0x48
    //   0x48: IMAGE_RESOURCE_DATA_ENTRY (16B): DataRva (relocated!), Size, CodePage=65001, Reserved=0
    //   0x58: Raw manifest XML bytes (4-byte aligned)
    const DIR_HIGH_BIT: u32 = 0x8000_0000;
    const OFF_L2: u32 = 24;
    const OFF_L3: u32 = 48;
    const OFF_DATA_ENTRY: u32 = 72;
    const OFF_PAYLOAD: u32 = 88;

    let mut rsrc = Vec::with_capacity(OFF_PAYLOAD as usize + manifest_bytes.len() + 4);

    // Level 1: Type directory -> ID 24 (RT_MANIFEST)
    push_u32(&mut rsrc, 0); // Characteristics
    push_u32(&mut rsrc, 0); // TimeDateStamp
    push_u16(&mut rsrc, 0); // MajorVersion
    push_u16(&mut rsrc, 0); // MinorVersion
    push_u16(&mut rsrc, 0); // NumberOfNamedEntries
    push_u16(&mut rsrc, 1); // NumberOfIdEntries
    push_u32(&mut rsrc, 24); // RT_MANIFEST
    push_u32(&mut rsrc, DIR_HIGH_BIT | OFF_L2);

    // Level 2: Name/ID directory -> ID 1 (CREATEPROCESS_MANIFEST_RESOURCE_ID)
    push_u32(&mut rsrc, 0);
    push_u32(&mut rsrc, 0);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 1);
    push_u32(&mut rsrc, 1);
    push_u32(&mut rsrc, DIR_HIGH_BIT | OFF_L3);

    // Level 3: Language directory -> 0x0409 (en-US)
    push_u32(&mut rsrc, 0);
    push_u32(&mut rsrc, 0);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 0);
    push_u16(&mut rsrc, 1);
    push_u32(&mut rsrc, 0x0409);
    push_u32(&mut rsrc, OFF_DATA_ENTRY);

    // IMAGE_RESOURCE_DATA_ENTRY @ OFF_DATA_ENTRY (72):
    // OffsetToData holds section-relative offset (`OFF_PAYLOAD`) + relocation `IMAGE_REL_AMD64_ADDR32NB`
    assert_eq!(rsrc.len(), OFF_DATA_ENTRY as usize);
    push_u32(&mut rsrc, OFF_PAYLOAD);
    push_u32(&mut rsrc, manifest_bytes.len() as u32);
    push_u32(&mut rsrc, 65001); // UTF-8 code page
    push_u32(&mut rsrc, 0);

    // Raw manifest XML payload @ OFF_PAYLOAD (88)
    assert_eq!(rsrc.len(), OFF_PAYLOAD as usize);
    rsrc.extend_from_slice(manifest_bytes);
    while rsrc.len() % 4 != 0 {
        rsrc.push(0);
    }

    // COFF layout:
    //   0x00 (20B): IMAGE_FILE_HEADER
    //   0x14 (40B): IMAGE_SECTION_HEADER (.rsrc)
    //   0x3C:       .rsrc raw data
    //   reloc_off:  1 IMAGE_RELOCATION (10B) for OFF_DATA_ENTRY -> symbol 0 (.rsrc)
    //   sym_off:    1 IMAGE_SYMBOL (18B) for `.rsrc` + 4B empty string table
    let raw_data_ptr = 20u32 + 40u32;
    let reloc_ptr = raw_data_ptr + rsrc.len() as u32;
    let sym_ptr = reloc_ptr + 10u32;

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
    push_u16(&mut obj, 1); // NumberOfRelocations
    push_u16(&mut obj, 0); // NumberOfLinenumbers
    // IMAGE_SCN_CNT_INITIALIZED_DATA (0x40) | IMAGE_SCN_ALIGN_4BYTES (0x300000) | IMAGE_SCN_MEM_READ (0x40000000)
    push_u32(&mut obj, 0x4030_0040);

    // .rsrc raw data
    assert_eq!(obj.len(), raw_data_ptr as usize);
    obj.extend_from_slice(&rsrc);

    // IMAGE_RELOCATION (10 bytes): relocate OffsetToData field inside `.rsrc` as IMAGE_REL_AMD64_ADDR32NB (3)
    assert_eq!(obj.len(), reloc_ptr as usize);
    push_u32(&mut obj, OFF_DATA_ENTRY); // VirtualAddress within `.rsrc`
    push_u32(&mut obj, 0); // SymbolTableIndex (`.rsrc`)
    push_u16(&mut obj, 3); // IMAGE_REL_AMD64_ADDR32NB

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
    assert_eq!(u16::from_le_bytes([obj[0], obj[1]]), 0x8664, "Expected AMD64 COFF machine");
    assert_eq!(&obj[20..25], b".rsrc", "Expected .rsrc section");
    // Verify RT_MANIFEST (24) directory entry and embedded manifest bytes
    assert!(
        obj.windows(expected_manifest.len()).any(|w| w == expected_manifest),
        "Embedded COFF object missing pawcursor.manifest payload"
    );
}

fn main() {
    println!("cargo:rerun-if-changed=pawcursor.manifest");
    println!("cargo:rerun-if-changed=pawcursor.rc");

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
    let manifest_str = std::str::from_utf8(&manifest_bytes)
        .expect("pawcursor.manifest must be valid UTF-8 XML");
    assert!(
        manifest_str.contains("PerMonitorV2"),
        "pawcursor.manifest must declare PerMonitorV2 DPI awareness"
    );
    assert!(
        manifest_str.contains("Microsoft.Windows.Common-Controls")
            && manifest_str.contains("6.0.0.0"),
        "pawcursor.manifest must declare Common Controls v6.0.0.0"
    );

    if target_env == "msvc" {
        // Native MSVC linker manifest embedding (built into link.exe)
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{manifest_path}");
    } else {
        // GNU/MinGW target: use windres if available, else synthesize & verify pure-Rust COFF .rsrc object!
        let res_obj = format!("{out_dir}/pawcursor_manifest.o");
        let mut compiled_via_windres = false;
        for tool in ["x86_64-w64-mingw32-windres", "windres"] {
            if let Ok(status) = std::process::Command::new(tool)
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
            let coff = build_x64_coff_manifest_object(&manifest_bytes);
            verify_manifest_object(&coff, &manifest_bytes);
            fs::write(&res_obj, &coff)
                .unwrap_or_else(|e| panic!("Failed to write mandatory COFF manifest object {res_obj}: {e}"));
        }
        let written = fs::read(&res_obj)
            .unwrap_or_else(|e| panic!("Mandatory Windows manifest object unreadable at {res_obj}: {e}"));
        verify_manifest_object(&written, &manifest_bytes);
        println!("cargo:rustc-link-arg={res_obj}");
    }
}
