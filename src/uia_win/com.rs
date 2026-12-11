//! COM state of the UI Automation worker thread: apartment setup, cache
//! requests, error mapping and VARIANT reads.

use std::sync::mpsc;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_I4, VariantClear,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationElement, TreeScope, TreeScope_Children, TreeScope_Element,
    UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId,
    UIA_E_ELEMENTNOTAVAILABLE, UIA_E_ELEMENTNOTENABLED, UIA_E_TIMEOUT,
    UIA_HasKeyboardFocusPropertyId, UIA_IsEnabledPropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId, UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId, UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId, UIA_NamePropertyId, UIA_PROPERTY_ID,
    UIA_RuntimeIdPropertyId, UIA_ValueValuePropertyId,
};
use windows::core::Interface;

use crate::error::{Error, Result};

use super::{Job, unconfirmed};

/// IUIAutomation2 timeouts, in milliseconds.
const CONNECTION_TIMEOUT_MS: u32 = 2000;
const TRANSACTION_TIMEOUT_MS: u32 = 3000;

/// Balances a successful `CoInitializeEx` on the worker thread.
struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Apartment is only created after a successful CoInitializeEx on this worker thread and is dropped on that same
        // thread, so this balances exactly one initialisation.
        unsafe { CoUninitialize() };
    }
}

pub(super) fn worker(inbox: mpsc::Receiver<Job>, ready: mpsc::SyncSender<Result<()>>) {
    // Physical pixels for BoundingRectangle, like window rects. This thread
    // is ours, so the guard simply lives as long as the worker.
    let _dpi = crate::dpi::DpiGuard::enter().ok();
    // SAFETY: Called on the worker thread that owns the apartment, with no reserved pointer (None) as required; the result
    // is checked and Apartment later balances a success with CoUninitialize.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() {
        let _ = ready.send(Err(Error::Uia(format!(
            "CoInitializeEx failed: 0x{:08X}",
            hr.0 as u32
        ))));
        return;
    }
    let _apartment = Apartment;
    // Declared after the apartment, so COM objects drop before CoUninitialize.
    let com = match Com::new() {
        Ok(com) => com,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    while let Ok(job) = inbox.recv() {
        job(&com);
    }
}

/// COM state that never leaves the worker thread.
pub(crate) struct Com {
    pub(super) automation: IUIAutomation,
    /// Element properties only.
    pub(super) props: IUIAutomationCacheRequest,
    /// Element plus control-view children, with the same properties.
    pub(super) children: IUIAutomationCacheRequest,
}

const PROPERTIES: [UIA_PROPERTY_ID; 16] = [
    UIA_RuntimeIdPropertyId,
    UIA_ControlTypePropertyId,
    UIA_NamePropertyId,
    UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_IsEnabledPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsKeyboardFocusablePropertyId,
    UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_ValueValuePropertyId,
];

impl Com {
    fn new() -> Result<Self> {
        // SAFETY: COM was initialised on this thread in `worker` before `Com::new` runs; CoCreateInstance receives static CLSID
        // references and no outer aggregate, and the returned interfaces are owned smart pointers.
        unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                    .map_err(|e| com_error("CoCreateInstance(CUIAutomation)", &e))?;
            if let Ok(automation2) = automation.cast::<IUIAutomation2>() {
                // Best effort: older systems keep their default timeouts.
                let _ = automation2.SetConnectionTimeout(CONNECTION_TIMEOUT_MS);
                let _ = automation2.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS);
            }
            let props = cache_request(&automation, TreeScope_Element)?;
            let children = cache_request(
                &automation,
                TreeScope(TreeScope_Element.0 | TreeScope_Children.0),
            )?;
            Ok(Self {
                automation,
                props,
                children,
            })
        }
    }
}

fn cache_request(
    automation: &IUIAutomation,
    scope: TreeScope,
) -> Result<IUIAutomationCacheRequest> {
    // SAFETY: `automation` is a live IUIAutomation owned by `Com` on the COM-initialised worker thread; every call returns
    // owned interface pointers or errors, and no raw pointers are passed in.
    unsafe {
        let condition = automation
            .ControlViewCondition()
            .map_err(|e| com_error("ControlViewCondition", &e))?;
        let request = automation
            .CreateCacheRequest()
            .map_err(|e| com_error("CreateCacheRequest", &e))?;
        for property in PROPERTIES {
            request
                .AddProperty(property)
                .map_err(|e| com_error("CacheRequest.AddProperty", &e))?;
        }
        request
            .SetTreeScope(scope)
            .map_err(|e| com_error("CacheRequest.SetTreeScope", &e))?;
        request
            .SetTreeFilter(&condition)
            .map_err(|e| com_error("CacheRequest.SetTreeFilter", &e))?;
        Ok(request)
    }
}

/// Maps a COM failure; context is a static API name, never app text.
pub(super) fn com_error(context: &str, error: &windows::core::Error) -> Error {
    let code = error.code().0 as u32;
    match code {
        UIA_E_ELEMENTNOTAVAILABLE => Error::ElementNotFound,
        UIA_E_ELEMENTNOTENABLED => Error::InvalidArgument("element is disabled"),
        UIA_E_TIMEOUT => Error::Uia(format!("{context}: the app did not respond in time")),
        _ => Error::Uia(format!(
            "{context} failed: 0x{code:08X} {}",
            error.message()
        )),
    }
}

/// Like [`com_error`] for a call that may already have acted: a UIA timeout
/// there means the action was sent but its outcome is unknown.
pub(super) fn action_error(context: &str, error: &windows::core::Error) -> Error {
    if error.code().0 as u32 == UIA_E_TIMEOUT {
        unconfirmed()
    } else {
        com_error(context, error)
    }
}

/// Reads and frees a VARIANT.
pub(super) struct Variant(VARIANT);

impl Variant {
    fn bool(&self) -> bool {
        // SAFETY: `self.0` is a VARIANT owned by this wrapper; `vt` is checked to be VT_BOOL before the `boolVal` union field is read.
        unsafe {
            let inner = &self.0.Anonymous.Anonymous;
            inner.vt == VT_BOOL && inner.Anonymous.boolVal.0 != 0
        }
    }
    /// A one-dimensional `VT_ARRAY | VT_I4` (RuntimeId), else empty.
    pub(super) fn i32_array(&self) -> Vec<i32> {
        // SAFETY: `self.0` is an initialised VARIANT owned by this wrapper; `vt` is checked to be VT_ARRAY|VT_I4 before `parray` is
        // used, and the SAFEARRAY pointer is null-checked. Dimension count, element size, and data pointer are validated
        // and the count bounded, so `from_raw_parts` reads `count` i32 values inside the array, which the VARIANT keeps
        // alive until it is cleared on drop.
        unsafe {
            let inner = &self.0.Anonymous.Anonymous;
            if inner.vt != VARENUM(VT_ARRAY.0 | VT_I4.0) {
                return Vec::new();
            }
            let array = inner.Anonymous.parray;
            if array.is_null() {
                return Vec::new();
            }
            let array = &*array;
            let count = array.rgsabound[0].cElements as usize;
            if array.cDims != 1 || array.cbElements != 4 || array.pvData.is_null() || count > 64 {
                return Vec::new();
            }
            std::slice::from_raw_parts(array.pvData as *const i32, count).to_vec()
        }
    }
    pub(super) fn string(&self) -> Option<String> {
        // SAFETY: `self.0` is an initialised VARIANT owned by this wrapper; `vt` is checked to be VT_BSTR before `bstrVal` is read,
        // and the BSTR is only borrowed to be copied into a String.
        unsafe {
            let inner = &self.0.Anonymous.Anonymous;
            (inner.vt == VT_BSTR).then(|| inner.Anonymous.bstrVal.to_string())
        }
    }
}

impl Drop for Variant {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a VARIANT exclusively owned by this wrapper, being dropped; VariantClear frees any owned payload and
        // leaves it VT_EMPTY, so it is never cleared twice.
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

pub(super) fn cached(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> Option<Variant> {
    // SAFETY: `element` is a live IUIAutomationElement on the COM-initialised worker thread; the property was requested in
    // the element's cache request, and the returned VARIANT is wrapped so it is cleared on drop.
    unsafe { element.GetCachedPropertyValue(property) }
        .ok()
        .map(Variant)
}

pub(super) fn cached_bool(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> bool {
    cached(element, property).is_some_and(|v| v.bool())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_errors_map_to_typed_errors() {
        let gone = windows::core::Error::from_hresult(windows::core::HRESULT(
            UIA_E_ELEMENTNOTAVAILABLE as i32,
        ));
        assert!(matches!(com_error("x", &gone), Error::ElementNotFound));
        let disabled = windows::core::Error::from_hresult(windows::core::HRESULT(
            UIA_E_ELEMENTNOTENABLED as i32,
        ));
        assert!(matches!(
            com_error("x", &disabled),
            Error::InvalidArgument("element is disabled")
        ));
        let hung = windows::core::Error::from_hresult(windows::core::HRESULT(UIA_E_TIMEOUT as i32));
        assert!(matches!(com_error("Walk", &hung), Error::Uia(m) if m.contains("did not respond")));
        let other =
            windows::core::Error::from_hresult(windows::core::HRESULT(0x8000_4005_u32 as i32));
        assert!(
            matches!(com_error("Walk", &other), Error::Uia(m) if m.starts_with("Walk failed: 0x80004005"))
        );
    }

    #[test]
    fn variant_reads_bool_and_string() {
        let mut v = VARIANT::default();
        // SAFETY: Test-only: `v` is a default (VT_EMPTY) VARIANT owned locally and mutated through an exclusive reference, so
        // setting `vt` and the matching `boolVal` union field keeps the VARIANT consistent for later reads.
        unsafe {
            let inner = &mut *v.Anonymous.Anonymous;
            inner.vt = VT_BOOL;
            inner.Anonymous.boolVal = windows::Win32::Foundation::VARIANT_BOOL(-1);
        }
        let v = Variant(v);
        assert!(v.bool());
        assert_eq!(v.string(), None);
        assert!(!Variant(VARIANT::default()).bool());
    }
}
