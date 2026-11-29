//! Embeds the Windows resources (icon, manifest, version info) by writing a
//! binary `.res` file directly and handing it to the MSVC linker. No resource
//! compiler (rc.exe) or extra crate is required.

#[path = "src/icon_art.rs"]
#[allow(dead_code)]
mod icon_art;

use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;

fn main() {
    println!("cargo:rerun-if-changed=src/icon_art.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || env != "msvc" {
        return;
    }

    let mut res = Vec::new();
    // A .res file starts with an empty entry.
    entry(&mut res, 0, 0, &[]);

    // Icon images and the group directory (resource id 1).
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    for (i, &s) in sizes.iter().enumerate() {
        let data = if s >= 256 {
            icon_art::icon_png(s)
        } else {
            icon_art::icon_dib(s)
        };
        let id = i as u16 + 1;
        entry(&mut res, RT_ICON, id, &data);
        group.push(if s >= 256 { 0 } else { s as u8 });
        group.push(if s >= 256 { 0 } else { s as u8 });
        group.extend_from_slice(&[0, 0]);
        group.extend_from_slice(&1u16.to_le_bytes());
        group.extend_from_slice(&32u16.to_le_bytes());
        group.extend_from_slice(&(data.len() as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, &group);
    entry(&mut res, RT_MANIFEST, 1, manifest().as_bytes());
    entry(&mut res, RT_VERSION, 1, &version_info());

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("mercit.res");
    std::fs::write(&out, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
    println!("cargo:rustc-link-arg-examples={}", out.display());
    println!("cargo:rustc-link-arg-examples=/MANIFEST:NO");
    // Our manifest replaces the linker's default one.
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// One resource: header with ordinal type and name, then DWORD-aligned data.
fn entry(res: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    let w32 = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    let w16 = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
    w32(res, data.len() as u32);
    w32(res, 32); // header size
    w16(res, 0xFFFF);
    w16(res, kind);
    w16(res, 0xFFFF);
    w16(res, name);
    w32(res, 0); // data version
    w16(res, if kind == 0 { 0 } else { 0x1030 }); // MOVEABLE | PURE | DISCARDABLE
    w16(res, if kind == 0 { 0 } else { 0x0409 }); // en-US
    w32(res, 0);
    w32(res, 0);
    res.extend_from_slice(data);
    pad4(res);
}

fn manifest() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="MercIt" version="{}.0" processorArchitecture="*"/>
  <description>MercIt screen capture</description>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0" processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application><supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/></application>
  </compatibility>
</assembly>
"#,
        env!("CARGO_PKG_VERSION")
    )
}

enum Val {
    None,
    Bin(Vec<u8>),
    Text(String),
}

/// A VS_VERSIONINFO tree node: header, key, value, children, 32-bit aligned.
fn node(key: &str, val: Val, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![0u8; 6];
    for c in key.encode_utf16().chain([0]) {
        v.extend_from_slice(&c.to_le_bytes());
    }
    pad4(&mut v);
    let (vlen, kind) = match &val {
        Val::None => (0u16, 1u16),
        Val::Bin(b) => {
            v.extend_from_slice(b);
            (b.len() as u16, 0)
        }
        Val::Text(t) => {
            let units: Vec<u16> = t.encode_utf16().chain([0]).collect();
            for c in &units {
                v.extend_from_slice(&c.to_le_bytes());
            }
            (units.len() as u16, 1)
        }
    };
    for c in children {
        pad4(&mut v);
        v.extend_from_slice(c);
    }
    let len = v.len() as u16;
    v[0..2].copy_from_slice(&len.to_le_bytes());
    v[2..4].copy_from_slice(&vlen.to_le_bytes());
    v[4..6].copy_from_slice(&kind.to_le_bytes());
    v
}

fn version_info() -> Vec<u8> {
    let p = |n: &str| std::env::var(n).unwrap().parse::<u32>().unwrap();
    let (maj, min, pat) = (
        p("CARGO_PKG_VERSION_MAJOR"),
        p("CARGO_PKG_VERSION_MINOR"),
        p("CARGO_PKG_VERSION_PATCH"),
    );
    let mut fixed = Vec::new();
    for x in [
        0xFEEF_04BDu32,
        0x0001_0000,
        (maj << 16) | min,
        pat << 16,
        (maj << 16) | min,
        pat << 16,
        0x3F,
        0,
        0x0004_0004, // VOS_NT_WINDOWS32
        1,           // VFT_APP
        0,
        0,
        0,
    ] {
        fixed.extend_from_slice(&x.to_le_bytes());
    }
    let version = env!("CARGO_PKG_VERSION").to_string();
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", "MercIt screen capture and annotation"),
        ("FileVersion", version.as_str()),
        ("InternalName", "mercit"),
        ("OriginalFilename", "mercit.exe"),
        ("ProductName", "MercIt"),
        ("ProductVersion", version.as_str()),
    ]
    .iter()
    .map(|(k, v)| node(k, Val::Text(v.to_string()), &[]))
    .collect();
    let table = node("040904B0", Val::None, &strings);
    let sfi = node("StringFileInfo", Val::None, &[table]);
    let mut translation = Vec::new();
    translation.extend_from_slice(&0x0409u16.to_le_bytes());
    translation.extend_from_slice(&0x04B0u16.to_le_bytes());
    let var = node("Translation", Val::Bin(translation), &[]);
    let vfi = node("VarFileInfo", Val::None, &[var]);
    node("VS_VERSION_INFO", Val::Bin(fixed), &[sfi, vfi])
}
