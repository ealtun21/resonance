//! The first step of `contrib/windows/attach-endpoint.ps1`, done in-process: does a render
//! endpoint already carry the Resonance APO? Only an endpoint that still needs it gets the
//! script, which is a `PowerShell` child process; [`installed_script`] finds the copy to run.
//!
//! The check may be stricter than the script's, never looser. An endpoint wrongly reported as
//! attached would stay without the equalizer; one wrongly reported as not attached only costs
//! the script run, and the script then decides for itself.

use std::path::{Path, PathBuf};

/// The per-endpoint attach script, compiled in for a daemon that was not installed.
pub(super) const SCRIPT: &str = include_str!("../../../../contrib/windows/attach-endpoint.ps1");
/// File name of the copy the installer puts next to the executables.
const INSTALLED_SCRIPT: &str = "attach-endpoint.ps1";

/// CLSID of the Resonance APO: `$clsid` in the script.
const APO_CLSID: &str = "{7C3D2A1E-9B6F-4E2A-8D5C-1F0A3B4C5D6E}";
/// Property set of the effect slots (`PKEY_FX_*`): `$fx` in the script.
const FX_PROPERTY_SET: &str = "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D}";
/// The effect slots the script looks at (`$allSlots`): 1 and 2 legacy, 5/6/7 SFX/MFX/EFX.
const FX_SLOTS: [&str; 5] = ["1", "2", "5", "6", "7"];
/// `HKLM` key of the render endpoints: `$renderSub` in the script.
const RENDER_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render";

/// `HKLM` path of an endpoint's effect properties: `$fxp` in the script. `None` unless `guid`
/// is a plain `{hex-and-hyphens}` id: `PowerShell` resolves anything else (wildcards, `..`) by
/// rules a registry open does not have, so the script answers for those.
fn fx_properties_path(guid: &str) -> Option<String> {
    guid.strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .map(|_| format!(r"{RENDER_KEY}\{guid}\FxProperties"))
}

/// Value names of the effect slots: `"$fx,$_"` in the script.
fn fx_slot_names() -> impl Iterator<Item = String> {
    FX_SLOTS
        .iter()
        .map(|slot| format!("{FX_PROPERTY_SET},{slot}"))
}

/// Whether a string value's raw data (UTF-16LE) is our CLSID the way the script's `-eq` sees
/// it: .NET drops one terminating NUL, and the comparison ignores case. Anything unusual (an
/// odd length, a second NUL) is "no", which leaves it to the script.
fn is_apo_clsid(data: &[u8]) -> bool {
    let text = data.strip_suffix(&[0, 0]).unwrap_or(data);
    text.len() == APO_CLSID.len() * 2
        && text
            .iter()
            .zip(APO_CLSID.encode_utf16().flat_map(u16::to_le_bytes))
            .all(|(got, want)| got.eq_ignore_ascii_case(&want))
}

/// The line the script prints on its fast path.
pub(super) fn already_attached(guid: &str) -> String {
    format!("attach-endpoint: already attached {guid}")
}

/// The script next to `exe`, where the installer puts it. `None` for a daemon that was not
/// installed (a development build, the e2e harness).
pub(super) fn installed_script(exe: &Path) -> Option<PathBuf> {
    let script = exe.parent()?.join(INSTALLED_SCRIPT);
    script.is_file().then_some(script)
}

/// The script's fast path: one of the endpoint's effect slots already holds our CLSID. A
/// missing or unreadable key is "no", as it is for the script.
#[cfg(target_os = "windows")]
pub(super) fn is_attached(guid: &str) -> bool {
    fx_properties_path(guid)
        .and_then(|path| windows_registry::LOCAL_MACHINE.open(path).ok())
        .is_some_and(|fx_properties| slots_hold_apo(&fx_properties))
}

/// Only a string value counts. The script would also take a multi-string that contains the
/// CLSID; nothing writes one, and it is left to the script.
#[cfg(target_os = "windows")]
fn slots_hold_apo(fx_properties: &windows_registry::Key) -> bool {
    use windows_registry::Type;
    fx_slot_names().any(|name| {
        fx_properties.get_value(name).is_ok_and(|value| {
            matches!(value.ty(), Type::String | Type::ExpandString) && is_apo_clsid(&value)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOWER_CLSID: &str = "{7c3d2a1e-9b6f-4e2a-8d5c-1f0a3b4c5d6e}";

    fn utf16le(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn constants_and_status_line_are_the_scripts_own() {
        // Whoever changes the script's fast path has to change this module with it.
        let script = SCRIPT.split_whitespace().collect::<Vec<_>>().join(" ");
        let slots = FX_SLOTS.map(|slot| format!("'{slot}'")).join(",");
        for line in [
            format!("$clsid = '{APO_CLSID}'"),
            format!("$fx = '{FX_PROPERTY_SET}'"),
            format!("$renderSub = '{RENDER_KEY}'"),
            format!("$allSlots = {slots}"),
            r#"$render = "HKLM:\$renderSub""#.to_owned(),
            r#"$fxp = "$render\$g\FxProperties""#.to_owned(),
            "$cur0 = Get-ItemProperty -Path $fxp -EA SilentlyContinue".to_owned(),
            r#"if ($cur0 -and ($allSlots | Where-Object { $cur0."$fx,$_" -eq $clsid })) {"#
                .to_owned(),
            format!("Write-Output \"{}\"; exit 0", already_attached("$g")),
        ] {
            assert!(script.contains(&line), "not in the script: {line}");
        }
    }

    #[test]
    fn slot_value_names_are_the_property_set_and_the_slot_number() {
        assert_eq!(
            fx_slot_names().collect::<Vec<_>>(),
            [
                "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},1",
                "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},2",
                "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},5",
                "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},6",
                "{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D},7",
            ]
        );
    }

    #[test]
    fn clsid_comparison_ignores_case_and_one_terminator_only() {
        assert!(is_apo_clsid(&utf16le(&format!("{APO_CLSID}\0"))));
        assert!(is_apo_clsid(&utf16le(&format!("{LOWER_CLSID}\0"))));
        assert!(is_apo_clsid(&utf16le(APO_CLSID)), "no terminator");

        for other in [
            String::new(),
            "\0".to_owned(),
            "{7C3D2A1E-9B6F-4E2A-8D5C-1F0A3B4C5D6F}\0".to_owned(),
            "7C3D2A1E-9B6F-4E2A-8D5C-1F0A3B4C5D6E\0".to_owned(),
            format!(" {APO_CLSID}\0"),
            format!("{APO_CLSID} \0"),
            format!("{APO_CLSID}\0\0"),
            format!("{APO_CLSID}\0{APO_CLSID}\0"),
            // U+0137 has the low byte of '7'.
            format!("{{\u{137}{}\0", APO_CLSID.get(2..).unwrap()),
        ] {
            assert!(!is_apo_clsid(&utf16le(&other)), "{other:?}");
        }

        let mut odd = utf16le(&format!("{APO_CLSID}\0"));
        odd.push(0);
        assert!(!is_apo_clsid(&odd), "odd length");
    }

    #[test]
    fn only_a_plain_guid_gets_a_registry_path() {
        assert_eq!(
            fx_properties_path("{0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0}").as_deref(),
            Some(
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0}\FxProperties"
            )
        );
        for odd in [
            "",
            "{}",
            "*",
            "{*}",
            "{0f1e?}",
            "{0f1e[2]}",
            r"{0f1e}\..\{2d3c}",
            "{0f1e 2d3c}",
            "0f1e2d3c",
            "{0f1e2d3c",
            "{0f1g}",
        ] {
            assert_eq!(fx_properties_path(odd), None, "{odd:?}");
        }
    }

    #[test]
    fn the_installed_script_is_the_one_next_to_the_executable() {
        let dir = std::env::temp_dir().join(format!("res-apo-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("resonanced.exe");
        assert_eq!(installed_script(&exe), None, "not installed");

        let script = dir.join("attach-endpoint.ps1");
        std::fs::write(&script, SCRIPT).unwrap();
        assert_eq!(installed_script(&exe), Some(script));

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_installer_puts_the_script_next_to_the_daemon() {
        let installer = include_str!("../../../../contrib/windows/resonance.iss");
        let dest_of = |file: &str| {
            installer
                .lines()
                .find(|line| line.starts_with("Source:") && line.contains(file))
                .and_then(|line| line.split_once("DestDir:"))
                .and_then(|(_, rest)| rest.split(';').next())
                .map(str::trim)
        };
        assert_eq!(
            dest_of(&format!("\"{INSTALLED_SCRIPT}\"")),
            Some(r#""{app}""#)
        );
        assert_eq!(dest_of(r"\resonanced.exe"), Some(r#""{app}""#));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_slot_holds_the_apo_only_as_a_string_in_a_slot_the_script_reads() {
        use windows_registry::CURRENT_USER;

        // A key of the test's own: the real endpoints under HKLM are never written.
        let path = r"Software\ResonanceTest-fx-slots";
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only clears what an aborted earlier run left behind"
        )]
        let _ = CURRENT_USER.remove_tree(path);
        let key = CURRENT_USER.create(path).unwrap();
        let slot = |n: u8| format!("{FX_PROPERTY_SET},{n}");
        assert!(!slots_hold_apo(&key), "no values");

        key.set_string(slot(3), APO_CLSID).unwrap();
        assert!(!slots_hold_apo(&key), "slot 3 is not one the script reads");
        key.set_string(slot(6), "{00000000-0000-0000-0000-000000000001}")
            .unwrap();
        assert!(!slots_hold_apo(&key), "another effect");
        key.set_u32(slot(7), 1).unwrap();
        assert!(!slots_hold_apo(&key), "not a string");
        key.set_multi_string(slot(2).as_str(), &[APO_CLSID])
            .unwrap();
        assert!(
            !slots_hold_apo(&key),
            "a multi-string is left to the script"
        );

        key.set_string(slot(5), LOWER_CLSID).unwrap();
        assert!(slots_hold_apo(&key), "any case");
        key.remove_value(slot(5)).unwrap();
        assert!(!slots_hold_apo(&key));
        key.set_expand_string(slot(1), APO_CLSID).unwrap();
        assert!(
            slots_hold_apo(&key),
            "an expandable string with nothing to expand"
        );

        CURRENT_USER.remove_tree(path).unwrap();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn an_endpoint_that_does_not_exist_is_not_attached() {
        assert!(!is_attached("{00000000-0000-0000-0000-000000000000}"));
        assert!(!is_attached(""));
    }
}
