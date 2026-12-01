use std::ffi::c_void;

use windows::Win32::Devices::FunctionDiscovery::{
    PKEY_Device_DeviceDesc, PKEY_Device_MatchingDeviceId, PKEY_DeviceInterface_FriendlyName,
};
use windows::Win32::Foundation::{BOOL, E_FAIL, RPC_E_CHANGED_MODE};
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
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
        && capture == STOCK_CAPTURE
        && matches!(adapter, STOCK_ADAPTER | ADAPTER_NAME)
}

pub fn name_virtual_microphone() -> Result<()> {
    let _apartment = ComApartment::initialize()?;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)? };
    let devices = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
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
        let capture = read_label(&store, &PKEY_Device_DeviceDesc)?;
        let adapter = read_label(&store, &PKEY_DeviceInterface_FriendlyName)?;
        if should_rename(&hardware_id, &capture, &adapter) {
            if candidate.is_some() {
                return Err(Error::new(
                    E_FAIL,
                    "More than one VB-CABLE microphone matches.",
                ));
            }
            candidate = Some((device, capture, adapter));
        }
    }
    let Some((device, old_capture, old_adapter)) = candidate else {
        return Ok(());
    };
    let policy: EndpointPolicy =
        unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_INPROC_SERVER)? };
    let id = unsafe { device.GetId()? };
    let result = apply_names(&device, &policy, PCWSTR(id.0), &old_capture, &old_adapter);
    unsafe { CoTaskMemFree(Some(id.0.cast())) };
    result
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
    use super::should_rename;

    #[test]
    fn brands_only_the_stock_basic_cable_capture_label() {
        assert!(should_rename(
            "VBAudioVACWDM",
            "CABLE Output",
            "VB-Audio Virtual Cable"
        ));
        assert!(should_rename("VBAUDIOVACWDM", "CABLE Output", "OpenEQ"));
        assert!(!should_rename("VBAudioVACWDM", "Microphone", "OpenEQ"));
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
}
