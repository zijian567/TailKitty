//! Pure-Rust FIPS 180-4 SHA-256 executable provenance helper (zero external crates).
//! Embeds exact `exe_size_bytes` and `exe_sha256` directly into benchmark & smoke JSON reports
//! so every empirical artifact cryptographically identifies the exact binary that produced it.

use serde::Serialize;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

#[derive(Debug, Clone, Serialize)]
pub struct ExeProvenance {
    pub exe_size_bytes: u64,
    pub exe_sha256: String,
    pub arch: String,
    pub macho_uuid: Option<String>,
}

/// Pure-Rust Mach-O `LC_UUID` parser supporting thin 64-bit Mach-O (`0xfeedfacf`) and
/// Universal fat Mach-O (`0xcafebabe`) files for the active CPU slice (`P2-R2-03`).
pub fn extract_macho_uuid_for_arch(bytes: &[u8], arch: &str) -> Option<String> {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const FAT_MAGIC: u32 = 0xcafe_babe;
    const CPU_TYPE_X86_64: u32 = 0x0100_0007;
    const CPU_TYPE_ARM64: u32 = 0x0100_000c;
    const LC_UUID: u32 = 0x1b;

    let read_u32_le = |off: usize| -> Option<u32> {
        let s = bytes.get(off..off + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_u32_be = |off: usize| -> Option<u32> {
        let s = bytes.get(off..off + 4)?;
        Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    };

    let target_cpu = match arch {
        "aarch64" | "arm64" => CPU_TYPE_ARM64,
        "x86_64" => CPU_TYPE_X86_64,
        _ => return None,
    };

    let slice_off: usize = if read_u32_be(0)? == FAT_MAGIC {
        let nfat = read_u32_be(4)? as usize;
        let mut found = None;
        for i in 0..nfat {
            let entry_off = 8usize.checked_add(i.checked_mul(20)?)?;
            let cputype = read_u32_be(entry_off)?;
            let offset = read_u32_be(entry_off + 8)? as usize;
            if cputype == target_cpu {
                found = Some(offset);
                break;
            }
        }
        found?
    } else if read_u32_le(0)? == MH_MAGIC_64 {
        0
    } else {
        return None;
    };

    if read_u32_le(slice_off)? != MH_MAGIC_64 {
        return None;
    }
    // P2-R3-03: Validate the Mach-O header `cputype` matches `target_cpu` for BOTH thin and fat binaries!
    if read_u32_le(slice_off + 4)? != target_cpu {
        return None;
    }
    let ncmds = read_u32_le(slice_off + 16)? as usize;
    let mut cmd_off = slice_off.checked_add(32)?; // sizeof(mach_header_64) = 32
    for _ in 0..ncmds {
        let cmd = read_u32_le(cmd_off)?;
        let cmdsize = read_u32_le(cmd_off + 4)? as usize;
        if cmdsize < 8 {
            return None;
        }
        if cmd == LC_UUID && cmdsize >= 24 {
            let u = bytes.get(cmd_off + 8..cmd_off + 24)?;
            return Some(format!(
                "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                u[0], u[1], u[2], u[3],
                u[4], u[5],
                u[6], u[7],
                u[8], u[9],
                u[10], u[11], u[12], u[13], u[14], u[15]
            ));
        }
        cmd_off = cmd_off.checked_add(cmdsize)?;
    }
    None
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn current_exe_provenance() -> Result<ExeProvenance, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let bytes = std::fs::read(&exe).map_err(|e| format!("read current_exe failed: {e}"))?;
    let arch = std::env::consts::ARCH.to_string();
    let macho_uuid = extract_macho_uuid_for_arch(&bytes, &arch);
    Ok(ExeProvenance {
        exe_size_bytes: bytes.len() as u64,
        exe_sha256: sha256_hex(&bytes),
        arch,
        macho_uuid,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_fips_180_4_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn current_exe_provenance_populates_arch_and_macos_uuid() {
        let p = current_exe_provenance().expect("current_exe_provenance");
        assert_eq!(p.arch, std::env::consts::ARCH);
        assert_eq!(p.exe_sha256.len(), 64);
        #[cfg(target_os = "macos")]
        {
            let uuid = p.macho_uuid.expect("macOS Mach-O LC_UUID must be present");
            assert_eq!(uuid.len(), 36, "Expected canonical 36-char UUID, got {uuid}");
            assert_eq!(&uuid[8..9], "-");
            assert_eq!(&uuid[13..14], "-");
            assert_eq!(&uuid[18..19], "-");
            assert_eq!(&uuid[23..24], "-");
        }
    }

    #[test]
    fn macho_uuid_parser_enforces_cputype_on_thin_and_fat_inputs() {
        fn make_thin_macho(cputype: u32, uuid: [u8; 16]) -> Vec<u8> {
            let mut buf = Vec::with_capacity(56);
            buf.extend_from_slice(&0xfeed_facfu32.to_le_bytes()); // MH_MAGIC_64
            buf.extend_from_slice(&cputype.to_le_bytes()); // cputype
            buf.extend_from_slice(&0u32.to_le_bytes()); // cpusubtype
            buf.extend_from_slice(&2u32.to_le_bytes()); // MH_EXECUTE
            buf.extend_from_slice(&1u32.to_le_bytes()); // ncmds = 1
            buf.extend_from_slice(&24u32.to_le_bytes()); // sizeofcmds
            buf.extend_from_slice(&0u32.to_le_bytes()); // flags
            buf.extend_from_slice(&0u32.to_le_bytes()); // reserved
            // LC_UUID (cmd=0x1b, cmdsize=24)
            buf.extend_from_slice(&0x1bu32.to_le_bytes());
            buf.extend_from_slice(&24u32.to_le_bytes());
            buf.extend_from_slice(&uuid);
            buf
        }

        let arm_uuid = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10];
        let x64_uuid = [0xaa, 0xbb, 0xcc, 0xdd, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0x00, 0xee, 0xff];
        let thin_arm = make_thin_macho(0x0100_000c, arm_uuid);
        let thin_x64 = make_thin_macho(0x0100_0007, x64_uuid);

        assert_eq!(
            extract_macho_uuid_for_arch(&thin_arm, "aarch64").as_deref(),
            Some("01020304-0506-0708-090A-0B0C0D0E0F10")
        );
        // Opposite architecture on thin Mach-O MUST return None (P2-R3-03)!
        assert_eq!(extract_macho_uuid_for_arch(&thin_arm, "x86_64"), None);
        assert_eq!(extract_macho_uuid_for_arch(&thin_x64, "aarch64"), None);
        assert_eq!(
            extract_macho_uuid_for_arch(&thin_x64, "x86_64").as_deref(),
            Some("AABBCCDD-1122-3344-5566-77889900EEFF")
        );

        // Fat Mach-O containing both x86_64 (offset 64) and arm64 (offset 128)
        let mut fat = vec![0u8; 128 + thin_arm.len()];
        fat[0..4].copy_from_slice(&0xcafe_babeu32.to_be_bytes());
        fat[4..8].copy_from_slice(&2u32.to_be_bytes());
        // arch 0: x86_64 @ offset 64
        fat[8..12].copy_from_slice(&0x0100_0007u32.to_be_bytes());
        fat[16..20].copy_from_slice(&64u32.to_be_bytes());
        fat[20..24].copy_from_slice(&(thin_x64.len() as u32).to_be_bytes());
        // arch 1: arm64 @ offset 128
        fat[28..32].copy_from_slice(&0x0100_000cu32.to_be_bytes());
        fat[36..40].copy_from_slice(&128u32.to_be_bytes());
        fat[40..44].copy_from_slice(&(thin_arm.len() as u32).to_be_bytes());
        fat[64..64 + thin_x64.len()].copy_from_slice(&thin_x64);
        fat[128..128 + thin_arm.len()].copy_from_slice(&thin_arm);

        assert_eq!(
            extract_macho_uuid_for_arch(&fat, "aarch64").as_deref(),
            Some("01020304-0506-0708-090A-0B0C0D0E0F10")
        );
        assert_eq!(
            extract_macho_uuid_for_arch(&fat, "x86_64").as_deref(),
            Some("AABBCCDD-1122-3344-5566-77889900EEFF")
        );
        assert_eq!(extract_macho_uuid_for_arch(&fat, "riscv64"), None);

        // P2-R4-01: Opposite-architecture inner Mach-O header inside fat slices MUST return None!
        let mut bad_arm = fat.clone();
        bad_arm[132..136].copy_from_slice(&0x0100_0007u32.to_le_bytes()); // arm64 fat entry -> x86_64 inner header
        assert_eq!(extract_macho_uuid_for_arch(&bad_arm, "aarch64"), None);

        let mut bad_x64 = fat.clone();
        bad_x64[68..72].copy_from_slice(&0x0100_000cu32.to_le_bytes()); // x86_64 fat entry -> arm64 inner header
        assert_eq!(extract_macho_uuid_for_arch(&bad_x64, "x86_64"), None);

        // Also verify single-arch fat containers reject requests for the absent opposite architecture
        let mut fat_only_arm = vec![0u8; 64 + thin_arm.len()];
        fat_only_arm[0..4].copy_from_slice(&0xcafe_babeu32.to_be_bytes());
        fat_only_arm[4..8].copy_from_slice(&1u32.to_be_bytes());
        fat_only_arm[8..12].copy_from_slice(&0x0100_000cu32.to_be_bytes());
        fat_only_arm[16..20].copy_from_slice(&64u32.to_be_bytes());
        fat_only_arm[20..24].copy_from_slice(&(thin_arm.len() as u32).to_be_bytes());
        fat_only_arm[64..64 + thin_arm.len()].copy_from_slice(&thin_arm);
        assert_eq!(
            extract_macho_uuid_for_arch(&fat_only_arm, "aarch64").as_deref(),
            Some("01020304-0506-0708-090A-0B0C0D0E0F10")
        );
        assert_eq!(extract_macho_uuid_for_arch(&fat_only_arm, "x86_64"), None);
    }
}
