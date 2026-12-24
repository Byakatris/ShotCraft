use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn push_res_record(out: &mut Vec<u8>, res_type: u16, res_id: u16, mem_flags: u16, lang_id: u16, data: &[u8]) {
    let data_size = u32::try_from(data.len()).expect("icon resource exceeds u32 size");
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes());
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&mem_flags.to_le_bytes());
    out.extend_from_slice(&lang_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn ico_to_win32_res(ico: &[u8]) -> Result<Vec<u8>, String> {
    if ico.len() < 6 {
        return Err("assets/app_icon.ico is too short".to_string());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 {
        return Err("assets/app_icon.ico has invalid ICONDIR header".to_string());
    }
    let table_end = 6 + count * 16;
    if ico.len() < table_end {
        return Err("assets/app_icon.ico ICONDIRENTRY table is truncated".to_string());
    }

    let mut res = Vec::with_capacity(ico.len() + 512);
    // Required 32-byte empty Win32 .res header record.
    push_res_record(&mut res, 0, 0, 0, 0, &[]);

    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const MEM_FLAGS: u16 = 0x1030; // MOVEABLE | PURE | DISCARDABLE
    const LANG_EN_US: u16 = 0x0409;

    let mut group_icon = Vec::with_capacity(6 + count * 14);
    group_icon.extend_from_slice(&0u16.to_le_bytes());
    group_icon.extend_from_slice(&1u16.to_le_bytes());
    group_icon.extend_from_slice(&(count as u16).to_le_bytes());

    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let end = offset
            .checked_add(size)
            .ok_or_else(|| "ICO entry offset overflow".to_string())?;
        if end > ico.len() {
            return Err(format!("ICO entry {i} extends past end of file"));
        }
        let res_id = u16::try_from(i + 1).map_err(|_| "Too many ICO entries".to_string())?;
        push_res_record(&mut res, RT_ICON, res_id, MEM_FLAGS, LANG_EN_US, &ico[offset..end]);
        group_icon.extend_from_slice(&entry[0..12]);
        group_icon.extend_from_slice(&res_id.to_le_bytes());
    }

    push_res_record(&mut res, RT_GROUP_ICON, 1, MEM_FLAGS, LANG_EN_US, &group_icon);
    Ok(res)
}

fn find_windres(target_arch: &str) -> (&'static str, Option<&'static str>) {
    match target_arch {
        "x86_64" => ("pe-x86-64", Some("x86_64-w64-mingw32-windres")),
        "x86" => ("pe-i386", Some("i686-w64-mingw32-windres")),
        _ => ("pe-x86-64", None),
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    println!("cargo:rerun-if-changed=assets/app_icon.ico");
    let ico_path = PathBuf::from("assets/app_icon.ico");
    let ico = fs::read(&ico_path).expect("failed to read assets/app_icon.ico");
    let res_bytes = ico_to_win32_res(&ico).expect("failed to convert assets/app_icon.ico to Win32 .res");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res_path = out_dir.join("app_icon.res");
    fs::write(&res_path, &res_bytes).expect("failed to write app_icon.res");

    match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => {
            println!("cargo:rustc-link-arg-bin=shotcraft={}", res_path.display());
        }
        Ok("gnu") => {
            let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
            let (bfd_target, prefixed) = find_windres(&target_arch);
            let obj_path = out_dir.join("app_icon.o");
            let mut candidates: Vec<&str> = Vec::with_capacity(2);
            if let Some(bin) = prefixed {
                candidates.push(bin);
            }
            candidates.push("windres");

            let mut last_err = String::new();
            let mut succeeded = false;
            for bin in candidates {
                match Command::new(bin)
                    .args(["-J", "res", "-O", "coff", &format!("--target={bfd_target}"), "-i"])
                    .arg(&res_path)
                    .arg("-o")
                    .arg(&obj_path)
                    .status()
                {
                    Ok(status) if status.success() => {
                        succeeded = true;
                        break;
                    }
                    Ok(status) => {
                        last_err = format!("{bin} exited with {status}");
                    }
                    Err(e) => {
                        last_err = format!("failed to run {bin}: {e}");
                    }
                }
            }
            if !succeeded {
                panic!("Could not convert app_icon.res to COFF object for windows-gnu: {last_err}");
            }
            println!("cargo:rustc-link-arg-bin=shotcraft={}", obj_path.display());
        }
        other => {
            panic!("Unsupported Windows CARGO_CFG_TARGET_ENV for icon embedding: {other:?}");
        }
    }
}
