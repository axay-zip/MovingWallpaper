//! Windows' XAML diagnostics interfaces, declared by hand from the Windows
//! SDK's `um/xamlom.h` (10.0.26100), because the `windows` crate leaves them
//! out. The method order is the vtable order and must not change.
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;

use windows::Win32::Foundation::RECT;
use windows_core::{BSTR, HRESULT, IUnknown, Interface, interface};

pub type InstanceHandle = u64;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SourceInfo {
    pub file_name: *const u16,
    pub line: u32,
    pub column: u32,
    pub char_pos: u32,
    pub hash: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParentChildRelation {
    pub parent: InstanceHandle,
    pub child: InstanceHandle,
    pub child_index: u32,
}

/// The strings are owned by the caller of the callback; never free them.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VisualElement {
    pub handle: InstanceHandle,
    pub src_info: SourceInfo,
    pub type_: *const u16,
    pub name: *const u16,
    pub num_children: u32,
}

/// `VisualMutationType`.
pub const MUTATION_ADD: i32 = 0;
pub const MUTATION_REMOVE: i32 = 1;

#[interface("AA7A8931-80E4-4FEC-8F3B-553F87B4966E")]
pub unsafe trait IVisualTreeServiceCallback: IUnknown {
    fn OnVisualTreeChange(
        &self,
        relation: ParentChildRelation,
        element: VisualElement,
        mutation: i32,
    ) -> HRESULT;
}

#[interface("A593B11A-D17F-48BB-8F66-83910731C8A5")]
pub unsafe trait IVisualTreeService: IUnknown {
    fn AdviseVisualTreeChange(&self, callback: *mut c_void) -> HRESULT;
    fn UnadviseVisualTreeChange(&self, callback: *mut c_void) -> HRESULT;
    fn GetEnums(&self, count: *mut u32, enums: *mut *mut c_void) -> HRESULT;
    fn CreateInstance(
        &self,
        type_name: *const u16,
        value: *const u16,
        out: *mut InstanceHandle,
    ) -> HRESULT;
    fn GetPropertyValuesChain(
        &self,
        handle: InstanceHandle,
        source_count: *mut u32,
        sources: *mut *mut c_void,
        property_count: *mut u32,
        values: *mut *mut c_void,
    ) -> HRESULT;
    fn SetProperty(&self, handle: InstanceHandle, value: InstanceHandle, index: u32) -> HRESULT;
    fn ClearProperty(&self, handle: InstanceHandle, index: u32) -> HRESULT;
    fn GetCollectionCount(&self, handle: InstanceHandle, count: *mut u32) -> HRESULT;
    fn GetCollectionElements(
        &self,
        handle: InstanceHandle,
        start: u32,
        count: *mut u32,
        out: *mut *mut c_void,
    ) -> HRESULT;
    fn AddChild(&self, parent: InstanceHandle, child: InstanceHandle, index: u32) -> HRESULT;
    fn RemoveChild(&self, parent: InstanceHandle, index: u32) -> HRESULT;
    fn ClearChildren(&self, parent: InstanceHandle) -> HRESULT;
}

#[interface("18C9E2B6-3F43-4116-9F2B-FF935D7770D2")]
pub unsafe trait IXamlDiagnostics: IUnknown {
    fn GetDispatcher(&self, out: *mut *mut c_void) -> HRESULT;
    fn GetUiLayer(&self, out: *mut *mut c_void) -> HRESULT;
    fn GetApplication(&self, out: *mut *mut c_void) -> HRESULT;
    fn GetIInspectableFromHandle(&self, handle: InstanceHandle, out: *mut *mut c_void) -> HRESULT;
    fn GetHandleFromIInspectable(
        &self,
        inspectable: *mut c_void,
        out: *mut InstanceHandle,
    ) -> HRESULT;
    fn HitTest(&self, rect: RECT, count: *mut u32, out: *mut *mut InstanceHandle) -> HRESULT;
    fn RegisterInstance(&self, inspectable: *mut c_void, out: *mut InstanceHandle) -> HRESULT;
    /// The string is a BSTR the caller frees with `SysFreeString`.
    fn GetInitializationData(&self, out: *mut *mut u16) -> HRESULT;
}

/// The object behind a diagnostics handle.
pub fn object(diag: &IXamlDiagnostics, handle: InstanceHandle) -> Option<IUnknown> {
    let mut p: *mut c_void = std::ptr::null_mut();
    unsafe { diag.GetIInspectableFromHandle(handle, &mut p) }
        .ok()
        .ok()?;
    (!p.is_null()).then(|| unsafe { IUnknown::from_raw(p) })
}

/// The diagnostics handle of an object.
pub fn handle_of(diag: &IXamlDiagnostics, object: &impl Interface) -> Option<InstanceHandle> {
    let mut h = 0;
    unsafe { diag.GetHandleFromIInspectable(object.as_raw(), &mut h) }
        .ok()
        .ok()?;
    Some(h)
}

/// The text the core passed when it connected.
pub fn initialization_data(diag: &IXamlDiagnostics) -> Option<String> {
    let mut raw: *mut u16 = std::ptr::null_mut();
    unsafe { diag.GetInitializationData(&mut raw) }.ok().ok()?;
    // SAFETY: the call hands over a BSTR, which `BSTR` frees on drop.
    let text = unsafe { std::mem::transmute::<*mut u16, BSTR>(raw) };
    Some(String::from_utf16_lossy(&text))
}

/// Starts change reports for `callback` (an owned pointer it keeps).
pub fn advise(service: &IVisualTreeService, callback: *mut c_void) -> HRESULT {
    unsafe { service.AdviseVisualTreeChange(callback) }
}
