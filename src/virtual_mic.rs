use std::ffi::c_void;

use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_DeviceDesc, PKEY_Device_MatchingDeviceId, PKEY_DeviceInterface_FriendlyName,
};
use windows::Win32::Foundation::{BOOL, E_FAIL, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PVCHF_DEFAULT, PropVariantChangeType};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
use windows::core::{
    BSTR, Error, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PROPVARIANT, Result,
};

const BASIC_CABLE: &str = "VBAudioVACWDM";
const STOCK_ADAPTER: &str = "VB-Audio Virtual Cable";
const STOCK_CAPTURE: &str = "CABLE Output";
const STOCK_PLAYBACK: &str = "CABLE Input";
const RENAMED_CAPTURE: &str = "Microphone";
const ADAPTER_NAME: &str = "OpenEQ";
const CAPTURE_NAME: &str = "Microphone";
const ADAPTER_LABEL: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xb3f8fa53_0004_438e_9003_51a46e139bfc),
    pid: 6,
};
const POLICY_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

struct ComApartment(bool);

impl ComApartment {
    fn initialize() -> Result<Self> {
        let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if result == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        result.ok()?;
        Ok(Self(true))
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

#[repr(transparent)]
#[derive(Clone)]
struct EndpointPolicy(IUnknown);

unsafe impl Interface for EndpointPolicy {
    type Vtable = EndpointPolicyVtable;
    const IID: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
}

#[repr(C)]
struct EndpointPolicyVtable {
    base: IUnknown_Vtbl,
    methods_before_set_property_value: [usize; 9],
    set_property_value: unsafe extern "system" fn(
        *mut c_void,
        PCWSTR,
        BOOL,
        *const PROPERTYKEY,
        *const PROPVARIANT,
    ) -> HRESULT,
}

impl EndpointPolicy {
    fn set_label(&self, id: PCWSTR, key: &PROPERTYKEY, label: &str) -> Result<()> {
        let source = PROPVARIANT::from(label);
        let mut value = PROPVARIANT::new();
        unsafe {
            PropVariantChangeType(&mut value, &source, PVCHF_DEFAULT, VT_LPWSTR)?;
            (self.vtable().set_property_value)(self.as_raw(), id, BOOL(0), key, &value).ok()
        }
    }
}

fn read_label(store: &IPropertyStore, key: &PROPERTYKEY) -> Result<String> {
    let value = unsafe { store.GetValue(key)? };
    Ok(BSTR::try_from(&value)?.to_string())
}

fn should_rename(hardware_id: &str, capture: &str, adapter: &str) -> bool {
    hardware_id.eq_ignore_ascii_case(BASIC_CABLE)
        && matches!(capture, STOCK_CAPTURE | RENAMED_CAPTURE)
        && matches!(adapter, STOCK_ADAPTER | ADAPTER_NAME)
}

fn should_rename_playback(hardware_id: &str, playback: &str, adapter: &str) -> bool {
    hardware_id.eq_ignore_ascii_case(BASIC_CABLE)
        && playback == STOCK_PLAYBACK
        && matches!(adapter, STOCK_ADAPTER | ADAPTER_NAME)
}

pub fn is_virtual_capture(hardware_id: &str, capture: &str, adapter: &str) -> bool {
    hardware_id.eq_ignore_ascii_case(BASIC_CABLE)
        && matches!(capture, STOCK_CAPTURE | RENAMED_CAPTURE)
        && matches!(adapter, STOCK_ADAPTER | ADAPTER_NAME)
}

pub fn is_virtual_playback(hardware_id: &str, playback: &str, adapter: &str) -> bool {
    should_rename_playback(hardware_id, playback, adapter)
}

pub fn name_virtual_microphone() -> Result<()> {
    let _apartment = ComApartment::initialize()?;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)? };
    let policy: EndpointPolicy =
        unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_INPROC_SERVER)? };
    for (flow, is_capture) in [(eCapture, true), (eRender, false)] {
        let devices = unsafe { enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)? };
        let mut candidate: Option<(IMMDevice, String, String)> = None;
        for index in 0..unsafe { devices.GetCount()? } {
            let device = unsafe { devices.Item(index)? };
            let store = unsafe { device.OpenPropertyStore(STGM_READ)? };
            let Ok(hardware_id) = read_label(&store, &PKEY_Device_MatchingDeviceId) else {
                continue;
            };
            if !hardware_id.eq_ignore_ascii_case(BASIC_CABLE) {
                continue;
            }
            let endpoint = read_label(&store, &PKEY_Device_DeviceDesc)?;
            let adapter = read_label(&store, &PKEY_DeviceInterface_FriendlyName)?;
            let matches = if is_capture {
                should_rename(&hardware_id, &endpoint, &adapter)
            } else {
                should_rename_playback(&hardware_id, &endpoint, &adapter)
            };
            if matches {
                if candidate.is_some() {
                    return Err(Error::new(
                        E_FAIL,
                        "More than one VB-CABLE endpoint matches.",
                    ));
                }
                candidate = Some((device, endpoint, adapter));
            }
        }
        if let Some((device, old_endpoint, old_adapter)) = candidate {
            let id = unsafe { device.GetId()? };
            let result = if is_capture {
                apply_names(&device, &policy, PCWSTR(id.0), &old_endpoint, &old_adapter)
            } else {
                apply_playback_name(&device, &policy, PCWSTR(id.0), &old_adapter)
            };
            unsafe { CoTaskMemFree(Some(id.0.cast())) };
            result?;
        }
    }
    Ok(())
}

fn apply_playback_name(
    device: &IMMDevice,
    policy: &EndpointPolicy,
    id: PCWSTR,
    old_adapter: &str,
) -> Result<()> {
    if old_adapter == ADAPTER_NAME {
        return Ok(());
    }
    let result = policy.set_label(id, &ADAPTER_LABEL, ADAPTER_NAME);
    let store = unsafe { device.OpenPropertyStore(STGM_READ)? };
    let renamed = read_label(&store, &PKEY_DeviceInterface_FriendlyName)? == ADAPTER_NAME;
    if result.is_err() || !renamed {
        let _ = policy.set_label(id, &ADAPTER_LABEL, old_adapter);
        return Err(Error::new(
            E_FAIL,
            "Windows did not retain the OpenEQ playback name.",
        ));
    }
    Ok(())
}

pub fn virtual_output_name() -> Option<String> {
    let _apartment = ComApartment::initialize().ok()?;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER).ok()? };
    let devices = unsafe {
        enumerator
            .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
            .ok()?
    };
    let mut found = None;
    for index in 0..unsafe { devices.GetCount().ok()? } {
        let device = unsafe { devices.Item(index).ok()? };
        let store = unsafe { device.OpenPropertyStore(STGM_READ).ok()? };
        let Ok(hardware_id) = read_label(&store, &PKEY_Device_MatchingDeviceId) else {
            continue;
        };
        if !hardware_id.eq_ignore_ascii_case(BASIC_CABLE) {
            continue;
        }
        let playback = read_label(&store, &PKEY_Device_DeviceDesc).ok()?;
        let adapter = read_label(&store, &PKEY_DeviceInterface_FriendlyName).ok()?;
        if is_virtual_playback(&hardware_id, &playback, &adapter) {
            if found.is_some() {
                return None;
            }
            found = Some(format!("{playback} ({adapter})"));
        }
    }
    found
}

pub fn virtual_microphone_active() -> bool {
    let Ok(_apartment) = ComApartment::initialize() else {
        return false;
    };
    let Ok(enumerator) = (unsafe {
        CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
    }) else {
        return false;
    };
    let Ok(devices) = (unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) })
    else {
        return false;
    };
    for index in 0..unsafe { devices.GetCount().unwrap_or(0) } {
        let Ok(device) = (unsafe { devices.Item(index) }) else {
            continue;
        };
        let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
            continue;
        };
        let Ok(hardware_id) = read_label(&store, &PKEY_Device_MatchingDeviceId) else {
            continue;
        };
        let Ok(capture) = read_label(&store, &PKEY_Device_DeviceDesc) else {
            continue;
        };
        let Ok(adapter) = read_label(&store, &PKEY_DeviceInterface_FriendlyName) else {
            continue;
        };
        if is_virtual_capture(&hardware_id, &capture, &adapter) {
            return true;
        }
    }
    false
}

pub fn repair_names() -> Result<String> {
    name_virtual_microphone()?;
    let playback = virtual_output_name();
    let capture = virtual_microphone_active();
    Ok(match (playback, capture) {
        (Some(_), true) => {
            "OpenEQ is available to other apps. Reopen Discord if it still lists the old name."
                .into()
        }
        (Some(_), false) => {
            "The OpenEQ microphone is hidden in Windows. Enable it in Sound settings, then refresh."
                .into()
        }
        (None, _) => {
            "Windows is not exposing OpenEQ's audio route. Reinstall VB-CABLE, then restart Windows."
                .into()
        }
    })
}

fn apply_names(
    device: &IMMDevice,
    policy: &EndpointPolicy,
    id: PCWSTR,
    old_capture: &str,
    old_adapter: &str,
) -> Result<()> {
    let changed_adapter = old_adapter != ADAPTER_NAME;
    if changed_adapter {
        policy.set_label(id, &ADAPTER_LABEL, ADAPTER_NAME)?;
    }
    let result = (|| {
        policy.set_label(id, &PKEY_Device_DeviceDesc, CAPTURE_NAME)?;
        let store = unsafe { device.OpenPropertyStore(STGM_READ)? };
        if read_label(&store, &PKEY_Device_DeviceDesc)? != CAPTURE_NAME
            || read_label(&store, &PKEY_DeviceInterface_FriendlyName)? != ADAPTER_NAME
        {
            return Err(Error::new(
                E_FAIL,
                "Windows did not retain the OpenEQ microphone name.",
            ));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = policy.set_label(id, &PKEY_Device_DeviceDesc, old_capture);
        if changed_adapter {
            let _ = policy.set_label(id, &ADAPTER_LABEL, old_adapter);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{is_virtual_capture, is_virtual_playback, should_rename, should_rename_playback};

    #[test]
    fn brands_only_the_stock_basic_cable_capture_label() {
        assert!(should_rename(
            "VBAudioVACWDM",
            "CABLE Output",
            "VB-Audio Virtual Cable"
        ));
        assert!(should_rename("VBAUDIOVACWDM", "CABLE Output", "OpenEQ"));
        assert!(should_rename("VBAudioVACWDM", "Microphone", "OpenEQ"));
        assert!(!should_rename(
            "VBAudioVACWDM",
            "My custom mic",
            "VB-Audio Virtual Cable"
        ));
        assert!(!should_rename(
            "VBAudioVACWDM",
            "CABLE Input",
            "VB-Audio Virtual Cable"
        ));
        assert!(!should_rename(
            "another driver",
            "CABLE Output",
            "VB-Audio Virtual Cable"
        ));
    }

    #[test]
    fn playback_rename_targets_only_the_stock_input_label() {
        assert!(should_rename_playback(
            "VBAudioVACWDM",
            "CABLE Input",
            "VB-Audio Virtual Cable"
        ));
        assert!(should_rename_playback(
            "VBAudioVACWDM",
            "CABLE Input",
            "OpenEQ"
        ));
        assert!(!should_rename_playback(
            "VBAudioVACWDM",
            "CABLE In 16ch",
            "VB-Audio Virtual Cable"
        ));
        assert!(!should_rename_playback(
            "VBAudioVACWDM",
            "CABLE Input",
            "My Studio"
        ));
    }

    #[test]
    fn renamed_endpoints_are_still_recognized_as_the_virtual_route() {
        assert!(is_virtual_capture("VBAudioVACWDM", "Microphone", "OpenEQ"));
        assert!(is_virtual_capture(
            "VBAudioVACWDM",
            "CABLE Output",
            "VB-Audio Virtual Cable"
        ));
        assert!(!is_virtual_capture(
            "VBAudioVACWDM",
            "CABLE In 16ch",
            "OpenEQ"
        ));
        assert!(is_virtual_playback(
            "VBAudioVACWDM",
            "CABLE Input",
            "OpenEQ"
        ));
        assert!(!is_virtual_playback(
            "VBAudioVACWDM",
            "CABLE Input",
            "Some Other App"
        ));
    }
}
