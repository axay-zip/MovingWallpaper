//! The few Windows.UI.Xaml calls used on the taskbar's own thread, declared
//! by hand from the Windows SDK's `winrt/windows.ui.xaml*.h` (10.0.26100).
//!
//! Each interface derives from IInspectable; `#[interface]` cannot build on
//! it, so IInspectable's three methods are written out first, which gives the
//! same vtable. Placeholder methods only hold a slot and are never called.
#![allow(non_snake_case, dead_code)]

use std::ffi::c_void;

use engine::taskbar::Paint;
use windows::Win32::System::Com::{IAgileObject, IAgileObject_Impl};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows_core::{HRESULT, HSTRING, IInspectable, IUnknown, Interface, implement, interface};

#[interface("e75758c4-d25d-4b1d-971f-596f17f12baa")]
pub unsafe trait IVisualTreeHelperStatics: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn FindElementsInHostCoordinatesPoint(&self) -> HRESULT;
    fn FindElementsInHostCoordinatesRect(&self) -> HRESULT;
    fn FindAllElementsInHostCoordinatesPoint(&self) -> HRESULT;
    fn FindAllElementsInHostCoordinatesRect(&self) -> HRESULT;
    fn GetChild(&self, reference: *mut c_void, index: i32, out: *mut *mut c_void) -> HRESULT;
    fn GetChildrenCount(&self, reference: *mut c_void, out: *mut i32) -> HRESULT;
    fn GetParent(&self, reference: *mut c_void, out: *mut *mut c_void) -> HRESULT;
}

#[interface("5c526665-f60e-4912-af59-5fe0680f089d")]
pub unsafe trait IDependencyObject: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn GetValue(&self, dp: *mut c_void, out: *mut *mut c_void) -> HRESULT;
    fn SetValue(&self, dp: *mut c_void, value: *mut c_void) -> HRESULT;
    fn ClearValue(&self, dp: *mut c_void) -> HRESULT;
    fn ReadLocalValue(&self, dp: *mut c_void, out: *mut *mut c_void) -> HRESULT;
}

#[interface("29fed85d-3d22-43a1-add0-17027c08b212")]
pub unsafe trait IDependencyObject2: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn RegisterPropertyChangedCallback(
        &self,
        dp: *mut c_void,
        callback: *mut c_void,
        token: *mut i64,
    ) -> HRESULT;
    fn UnregisterPropertyChangedCallback(&self, dp: *mut c_void, token: i64) -> HRESULT;
}

/// The `DependencyPropertyChangedCallback` delegate.
#[interface("45883d16-27bf-4bc1-ac26-94c1601f3a49")]
pub unsafe trait IDependencyPropertyChangedCallback: IUnknown {
    fn Invoke(&self, sender: *mut c_void, dp: *mut c_void) -> HRESULT;
}

/// Tells the part when an element's Fill changed, whoever changed it.
#[implement(IDependencyPropertyChangedCallback, IAgileObject)]
struct FillChanged {
    handle: u64,
}

impl IDependencyPropertyChangedCallback_Impl for FillChanged_Impl {
    unsafe fn Invoke(&self, _sender: *mut c_void, _dp: *mut c_void) -> HRESULT {
        crate::fill_changed(self.handle);
        HRESULT(0)
    }
}

impl IAgileObject_Impl for FillChanged_Impl {}

#[interface("49e5f28f-8259-4d5c-aae0-83d56dbb68d9")]
pub unsafe trait IDependencyPropertyStatics: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn get_UnsetValue(&self, out: *mut *mut c_void) -> HRESULT;
}

#[interface("1d7b4c55-9df3-48dc-9194-9d306faa6089")]
pub unsafe trait IShapeStatics: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn get_FillProperty(&self, out: *mut *mut c_void) -> HRESULT;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub fn from_argb(v: u32) -> Color {
        Color {
            a: (v >> 24) as u8,
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        }
    }
}

#[interface("d935ce0c-86f5-4da6-8a27-b1619ef7f92b")]
pub unsafe trait ISolidColorBrushFactory: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn CreateInstanceWithColor(&self, color: Color, out: *mut *mut c_void) -> HRESULT;
}

#[interface("79bbcf4e-cd66-4f1b-a8b6-cd6d2977c18d")]
pub unsafe trait IAcrylicBrush: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn get_BackgroundSource(&self, out: *mut i32) -> HRESULT;
    fn put_BackgroundSource(&self, value: i32) -> HRESULT;
    fn get_TintColor(&self, out: *mut Color) -> HRESULT;
    fn put_TintColor(&self, value: Color) -> HRESULT;
    fn get_TintOpacity(&self, out: *mut f64) -> HRESULT;
    fn put_TintOpacity(&self, value: f64) -> HRESULT;
}

#[interface("81a32568-f6cc-4013-8363-928ae23b7a61")]
pub unsafe trait IAcrylicBrushFactory: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn CreateInstance(
        &self,
        outer: *mut c_void,
        inner: *mut *mut c_void,
        out: *mut *mut c_void,
    ) -> HRESULT;
}

/// `AcrylicBackgroundSource_HostBackdrop`: blur what is behind the window.
const HOST_BACKDROP: i32 = 0;

/// Only `get_Name` (slot 28 after IInspectable's three) is used.
#[interface("a391d09b-4a99-4b7c-9d8d-6fa5d01f6fbf")]
pub unsafe trait IFrameworkElement: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn s01(&self) -> HRESULT;
    fn s02(&self) -> HRESULT;
    fn s03(&self) -> HRESULT;
    fn s04(&self) -> HRESULT;
    fn s05(&self) -> HRESULT;
    fn s06(&self) -> HRESULT;
    fn s07(&self) -> HRESULT;
    fn s08(&self) -> HRESULT;
    fn s09(&self) -> HRESULT;
    fn s10(&self) -> HRESULT;
    fn s11(&self) -> HRESULT;
    fn s12(&self) -> HRESULT;
    fn s13(&self) -> HRESULT;
    fn s14(&self) -> HRESULT;
    fn s15(&self) -> HRESULT;
    fn s16(&self) -> HRESULT;
    fn s17(&self) -> HRESULT;
    fn s18(&self) -> HRESULT;
    fn s19(&self) -> HRESULT;
    fn s20(&self) -> HRESULT;
    fn s21(&self) -> HRESULT;
    fn s22(&self) -> HRESULT;
    fn s23(&self) -> HRESULT;
    fn s24(&self) -> HRESULT;
    fn s25(&self) -> HRESULT;
    fn s26(&self) -> HRESULT;
    fn s27(&self) -> HRESULT;
    fn get_Name(&self, out: *mut *mut c_void) -> HRESULT;
}

#[interface("93328409-4ea1-4afa-83dc-0c4e73e88bb1")]
pub unsafe trait IWindowStatics: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn get_Current(&self, out: *mut *mut c_void) -> HRESULT;
}

#[interface("3276167d-c9f6-462d-9de2-ae4c1fd8c2e5")]
pub unsafe trait IWindow: IUnknown {
    fn GetIids(&self) -> HRESULT;
    fn GetRuntimeClassName(&self) -> HRESULT;
    fn GetTrustLevel(&self) -> HRESULT;
    fn get_Bounds(&self) -> HRESULT;
    fn get_Visible(&self) -> HRESULT;
    fn get_Content(&self, out: *mut *mut c_void) -> HRESULT;
}

fn factory<T: Interface>(class: &str) -> windows_core::Result<T> {
    unsafe { RoGetActivationFactory::<IUnknown>(&HSTRING::from(class)) }?.cast()
}

/// Takes ownership of a COM pointer a call handed back, if any.
fn owned<T: Interface>(p: *mut c_void) -> Option<T> {
    (!p.is_null()).then(|| unsafe { T::from_raw(p) })
}

pub fn name_of(element: &IDependencyObject) -> String {
    let Ok(fe) = element.cast::<IFrameworkElement>() else {
        return String::new();
    };
    let mut h: *mut c_void = std::ptr::null_mut();
    if unsafe { fe.get_Name(&mut h) }.is_err() || h.is_null() {
        return String::new();
    }
    // SAFETY: get_Name hands over an HSTRING, which is one pointer.
    let name: HSTRING = unsafe { std::mem::transmute::<*mut c_void, HSTRING>(h) };
    name.to_string_lossy()
}

pub struct Tree {
    helper: IVisualTreeHelperStatics,
}

impl Tree {
    pub fn new() -> Option<Tree> {
        factory("Windows.UI.Xaml.Media.VisualTreeHelper")
            .ok()
            .map(|helper| Tree { helper })
    }

    pub fn parent(&self, of: &IDependencyObject) -> Option<IDependencyObject> {
        let mut p: *mut c_void = std::ptr::null_mut();
        unsafe { self.helper.GetParent(of.as_raw(), &mut p) }
            .ok()
            .ok()?;
        owned(p)
    }

    pub fn children(&self, of: &IDependencyObject) -> Vec<IDependencyObject> {
        let mut n = 0i32;
        if unsafe { self.helper.GetChildrenCount(of.as_raw(), &mut n) }.is_err() {
            return Vec::new();
        }
        (0..n)
            .filter_map(|i| {
                let mut c: *mut c_void = std::ptr::null_mut();
                unsafe { self.helper.GetChild(of.as_raw(), i, &mut c) }
                    .ok()
                    .ok()?;
                owned(c)
            })
            .collect()
    }

    /// The top of the tree an element is in.
    pub fn root(&self, from: IDependencyObject) -> IDependencyObject {
        let mut node = from;
        for _ in 0..256 {
            match self.parent(&node) {
                Some(p) => node = p,
                None => break,
            }
        }
        node
    }

    /// Every element named by `wanted` under `root`, depth first, with a
    /// limit so a huge tree cannot hold Explorer's thread for long.
    pub fn find<T: Copy>(
        &self,
        root: IDependencyObject,
        wanted: impl Fn(&str) -> Option<T>,
    ) -> Vec<(IDependencyObject, T)> {
        let mut found = Vec::new();
        let mut stack = vec![root];
        let mut seen = 0;
        while let Some(node) = stack.pop() {
            seen += 1;
            if seen > 5000 {
                break;
            }
            if let Some(t) = wanted(&name_of(&node)) {
                found.push((node.clone(), t));
            }
            stack.extend(self.children(&node));
        }
        found
    }
}

/// The content of this thread's XAML window, if the thread has one.
pub fn window_content() -> Option<IDependencyObject> {
    let statics: IWindowStatics = factory("Windows.UI.Xaml.Window").ok()?;
    let mut w: *mut c_void = std::ptr::null_mut();
    unsafe { statics.get_Current(&mut w) }.ok().ok()?;
    let window: IWindow = owned(w)?;
    let mut c: *mut c_void = std::ptr::null_mut();
    unsafe { window.get_Content(&mut c) }.ok().ok()?;
    owned::<IUnknown>(c)?.cast().ok()
}

/// What is needed on a XAML thread to read and change a shape's Fill.
pub struct Painter {
    fill: IUnknown,
    unset: IUnknown,
    solid: ISolidColorBrushFactory,
    acrylic: IAcrylicBrushFactory,
}

/// A rectangle's Fill as it was before we changed it.
#[derive(Clone)]
pub enum Original {
    /// Explorer had set no local value.
    None,
    Value(IUnknown),
}

impl Painter {
    pub fn new() -> Option<Painter> {
        let shapes: IShapeStatics = factory("Windows.UI.Xaml.Shapes.Shape").ok()?;
        let props: IDependencyPropertyStatics =
            factory("Windows.UI.Xaml.DependencyProperty").ok()?;
        let mut fill: *mut c_void = std::ptr::null_mut();
        unsafe { shapes.get_FillProperty(&mut fill) }.ok().ok()?;
        let mut unset: *mut c_void = std::ptr::null_mut();
        unsafe { props.get_UnsetValue(&mut unset) }.ok().ok()?;
        Some(Painter {
            fill: owned(fill)?,
            unset: owned(unset)?,
            solid: factory("Windows.UI.Xaml.Media.SolidColorBrush").ok()?,
            acrylic: factory("Windows.UI.Xaml.Media.AcrylicBrush").ok()?,
        })
    }

    /// Asks XAML to report every change of this element's Fill.
    pub fn watch(&self, e: &IDependencyObject, handle: u64) -> bool {
        let Ok(e2) = e.cast::<IDependencyObject2>() else {
            return false;
        };
        let callback: IDependencyPropertyChangedCallback = FillChanged { handle }.into();
        let mut token = 0i64;
        unsafe {
            e2.RegisterPropertyChangedCallback(self.fill.as_raw(), callback.as_raw(), &mut token)
        }
        .is_ok()
    }

    pub fn read(&self, e: &IDependencyObject) -> Option<Original> {
        let mut v: *mut c_void = std::ptr::null_mut();
        unsafe { e.ReadLocalValue(self.fill.as_raw(), &mut v) }
            .ok()
            .ok()?;
        match owned::<IUnknown>(v) {
            Some(v) if v != self.unset => Some(Original::Value(v)),
            _ => Some(Original::None),
        }
    }

    pub fn restore(&self, e: &IDependencyObject, original: &Original) -> HRESULT {
        unsafe {
            match original {
                Original::None => e.ClearValue(self.fill.as_raw()),
                Original::Value(v) => e.SetValue(self.fill.as_raw(), v.as_raw()),
            }
        }
    }

    pub fn paint(&self, e: &IDependencyObject, paint: Paint) -> HRESULT {
        match self.brush(paint) {
            Ok(brush) => unsafe { e.SetValue(self.fill.as_raw(), brush.as_raw()) },
            Err(err) => err.code(),
        }
    }

    fn brush(&self, paint: Paint) -> windows_core::Result<IInspectable> {
        match paint {
            Paint::Solid(argb) => {
                let mut b: *mut c_void = std::ptr::null_mut();
                unsafe {
                    self.solid
                        .CreateInstanceWithColor(Color::from_argb(argb), &mut b)
                }
                .ok()?;
                owned(b).ok_or_else(|| windows_core::Error::from_hresult(HRESULT(-1)))
            }
            Paint::Acrylic(argb) => {
                let mut inner: *mut c_void = std::ptr::null_mut();
                let mut b: *mut c_void = std::ptr::null_mut();
                unsafe {
                    self.acrylic
                        .CreateInstance(std::ptr::null_mut(), &mut inner, &mut b)
                }
                .ok()?;
                drop(owned::<IUnknown>(inner));
                let brush: IAcrylicBrush =
                    owned(b).ok_or_else(|| windows_core::Error::from_hresult(HRESULT(-1)))?;
                let tint = Color::from_argb(argb);
                unsafe {
                    brush.put_BackgroundSource(HOST_BACKDROP).ok()?;
                    brush.put_TintColor(Color { a: 255, ..tint }).ok()?;
                    brush.put_TintOpacity(f64::from(tint.a) / 255.0).ok()?;
                }
                brush.cast()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_from_argb() {
        assert_eq!(
            Color::from_argb(0x8011_2233),
            Color {
                a: 0x80,
                r: 0x11,
                g: 0x22,
                b: 0x33
            }
        );
    }
}
