//! Virtual desktop queries.
//!
//! Tracking uses the documented IVirtualDesktopManager. Switching desktops, moving windows and
//! detecting pinned windows need the undocumented shell interfaces, whose layout is build-specific.
//! Only the newest layout could be exercised on a real machine; the others follow the published
//! definitions and are selected by interface id and OS build.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL, CLSCTX_LOCAL_SERVER};

use crate::tree::WindowId;
use crate::workspace::DesktopId;

type Raw = *mut c_void;

/// An owned COM interface pointer.
struct Com(Raw);

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { self.method::<unsafe extern "system" fn(Raw) -> u32>(2)(self.0) };
    }
}

impl Com {
    /// The `index`-th vtable entry (0..=2 are IUnknown's), typed as `F`.
    unsafe fn method<F: Copy>(&self, index: usize) -> F {
        let vtable = *(self.0 as *const *const Raw);
        std::mem::transmute_copy(&*vtable.add(index))
    }

    fn create(clsid: u128, iid: u128, context: u32) -> Option<Com> {
        let mut out: Raw = null_mut();
        let hr = unsafe { CoCreateInstance(&GUID::from_u128(clsid), null_mut(), context, &GUID::from_u128(iid), &mut out) };
        // Lazily: a `Com` made of a null pointer would be released when it is dropped.
        (hr >= 0 && !out.is_null()).then(|| Com(out))
    }

    /// IServiceProvider::QueryService
    fn query_service(&self, service: u128, iid: u128) -> Option<Com> {
        let mut out: Raw = null_mut();
        let f: unsafe extern "system" fn(Raw, *const GUID, *const GUID, *mut Raw) -> i32 = unsafe { self.method(3) };
        let hr = unsafe { f(self.0, &GUID::from_u128(service), &GUID::from_u128(iid), &mut out) };
        (hr >= 0 && !out.is_null()).then(|| Com(out))
    }

    /// Calls a `HRESULT f(this, T* out)` method.
    fn get<T>(&self, index: usize, mut out: T) -> Option<T> {
        let f: unsafe extern "system" fn(Raw, *mut T) -> i32 = unsafe { self.method(index) };
        (unsafe { f(self.0, &mut out) } >= 0).then_some(out)
    }

    /// Calls a `HRESULT f(this, A arg, T* out)` method.
    fn get_for<A, T>(&self, index: usize, arg: A, mut out: T) -> Option<T> {
        let f: unsafe extern "system" fn(Raw, A, *mut T) -> i32 = unsafe { self.method(index) };
        (unsafe { f(self.0, arg, &mut out) } >= 0).then_some(out)
    }
}

const CLSID_VIRTUAL_DESKTOP_MANAGER: u128 = 0xAA509086_5CA9_4C25_8F95_589D3C07B48A;
const IID_VIRTUAL_DESKTOP_MANAGER: u128 = 0xA5CD92FF_29BE_454C_8D04_D82879FB3F1B;
const CLSID_IMMERSIVE_SHELL: u128 = 0xC2F03A33_21F5_47FA_B4BB_156362A2F239;
const IID_SERVICE_PROVIDER: u128 = 0x6D5140C1_7436_11CE_8034_00AA006009FA;
const CLSID_MANAGER_INTERNAL: u128 = 0xC5E0CDCA_7B6E_41B2_9FC4_D93975CC467B;

/// One build-specific shape of IVirtualDesktopManagerInternal.
struct Layout {
    min_build: u32,
    manager_iid: u128,
    desktop_iid: u128,
    /// GetCurrentDesktop, GetDesktops and SwitchDesktop take a monitor handle first.
    takes_monitor: bool,
    get_desktops: usize,
    switch_desktop: usize,
}

/// Newest first; the first one whose interface the shell actually implements wins.
const LAYOUTS: &[Layout] = &[
    // Windows 11 22631.3085+ and 24H2
    Layout { min_build: 22621, manager_iid: 0x53F5CA0B_158F_4124_900C_057158060B27, desktop_iid: 0x3F07F4BE_B107_441A_AF0F_39D82529072C, takes_monitor: false, get_desktops: 7, switch_desktop: 9 },
    // Windows 11 22621.2215+
    Layout { min_build: 22621, manager_iid: 0xA3175F2D_239C_4BD2_8AA0_EEBA8B0B138E, desktop_iid: 0x3F07F4BE_B107_441A_AF0F_39D82529072C, takes_monitor: false, get_desktops: 7, switch_desktop: 9 },
    // Windows 11 22449+ (same IID as 22000, with GetAllCurrentDesktops inserted)
    Layout { min_build: 22449, manager_iid: 0xB2F925B9_5A0F_4D2E_9F4D_2B1507593C10, desktop_iid: 0x536D3495_B208_4CC9_AE26_DE8111275BF8, takes_monitor: true, get_desktops: 8, switch_desktop: 10 },
    // Windows 11 22000
    Layout { min_build: 22000, manager_iid: 0xB2F925B9_5A0F_4D2E_9F4D_2B1507593C10, desktop_iid: 0x536D3495_B208_4CC9_AE26_DE8111275BF8, takes_monitor: true, get_desktops: 7, switch_desktop: 9 },
    // Windows 10 1803+
    Layout { min_build: 17661, manager_iid: 0xF31574D6_B682_4CDC_BD56_1827860ABEC6, desktop_iid: 0xFF72FFDD_BE7E_43FC_9C03_AD81681E88E4, takes_monitor: false, get_desktops: 7, switch_desktop: 9 },
];

pub(super) fn os_build() -> u32 {
    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }
    let mut info = OsVersionInfo { size: size_of::<OsVersionInfo>() as u32, major: 0, minor: 0, build: 0, platform: 0, service_pack: [0; 128] };
    unsafe { RtlGetVersion(&mut info) };
    info.build
}
const IID_VIEW_COLLECTION: u128 = 0x1841C6D7_4F9D_42C0_AF41_8747538F10E5;
const CLSID_PINNED_APPS: u128 = 0xB5A399E7_1C87_46B8_88E9_FC5747B171BD;
const IID_PINNED_APPS: u128 = 0x4CE81583_1E4C_4632_A621_07A53543148F;

const ZERO: GUID = GUID::from_u128(0);

fn id(guid: GUID) -> DesktopId {
    (guid.data1 as u128) << 96 | (guid.data2 as u128) << 80 | (guid.data3 as u128) << 64 | u64::from_be_bytes(guid.data4) as u128
}

/// The undocumented shell services.
struct Internal {
    layout: &'static Layout,
    manager: Com,
    views: Com,
    pinned: Com,
}

impl Internal {
    fn connect() -> Option<Internal> {
        let shell = Com::create(CLSID_IMMERSIVE_SHELL, IID_SERVICE_PROVIDER, CLSCTX_LOCAL_SERVER)?;
        let build = os_build();
        let (layout, manager) = LAYOUTS
            .iter()
            .filter(|l| build >= l.min_build)
            .find_map(|l| Some((l, shell.query_service(CLSID_MANAGER_INTERNAL, l.manager_iid)?)))?;
        crate::info!("Virtual desktop interface {:08x} (OS build {build})", layout.manager_iid >> 96);
        Some(Internal {
            layout,
            manager,
            views: shell.query_service(IID_VIEW_COLLECTION, IID_VIEW_COLLECTION)?,
            pinned: shell.query_service(CLSID_PINNED_APPS, IID_PINNED_APPS)?,
        })
    }

    /// IApplicationViewCollection::GetViewForHwnd
    fn view(&self, hwnd: WindowId) -> Option<Com> {
        self.views.get_for(6, hwnd, null_mut()).filter(|p: &Raw| !p.is_null()).map(Com)
    }

    /// A method returning an object, with the monitor argument where this build wants one.
    fn manager_object(&self, index: usize) -> Option<Com> {
        let object = if self.layout.takes_monitor { self.manager.get_for(index, 0isize, null_mut()) } else { self.manager.get(index, null_mut()) };
        object.filter(|p: &Raw| !p.is_null()).map(Com)
    }

    /// IVirtualDesktopManagerInternal::GetCurrentDesktop
    fn current(&self) -> Option<DesktopId> {
        self.manager_object(6)?.get(4, ZERO).map(id)
    }

    /// IVirtualDesktopManagerInternal::GetDesktops, as (id, IVirtualDesktop) in display order.
    fn desktops(&self) -> Vec<(DesktopId, Com)> {
        let Some(array) = self.manager_object(self.layout.get_desktops) else { return Vec::new() };
        let count: u32 = array.get(3, 0).unwrap_or(0); // IObjectArray::GetCount
        (0..count)
            .filter_map(|i| {
                // IObjectArray::GetAt
                let get_at: unsafe extern "system" fn(Raw, u32, *const GUID, *mut Raw) -> i32 = unsafe { array.method(4) };
                let mut desktop: Raw = null_mut();
                let hr = unsafe { get_at(array.0, i, &GUID::from_u128(self.layout.desktop_iid), &mut desktop) };
                let desktop = (hr >= 0 && !desktop.is_null()).then(|| Com(desktop))?;
                Some((id(desktop.get(4, ZERO)?), desktop)) // IVirtualDesktop::GetID
            })
            .collect()
    }
}

pub struct Desktops {
    manager: Option<Com>,
    internal: Option<Internal>,
    /// The desktop the user is looking at.
    pub current: DesktopId,
}

impl Desktops {
    /// COM must be initialised on the calling thread.
    pub fn new() -> Self {
        Self { manager: Com::create(CLSID_VIRTUAL_DESKTOP_MANAGER, IID_VIRTUAL_DESKTOP_MANAGER, CLSCTX_ALL), internal: Internal::connect(), current: 0 }
    }

    /// The desktop a window is on. Without virtual desktop support everything is on desktop 0.
    pub fn window_desktop(&self, hwnd: WindowId) -> Option<DesktopId> {
        let Some(manager) = &self.manager else { return Some(0) };
        manager.get_for(4, hwnd, ZERO).map(id).filter(|&d| d != 0)
    }

    pub fn is_on_current(&self, hwnd: WindowId) -> bool {
        let Some(manager) = &self.manager else { return true };
        manager.get_for(3, hwnd, 0i32) == Some(1)
    }

    /// Pinned windows show on every desktop.
    pub fn is_pinned(&self, hwnd: WindowId) -> bool {
        super::window::cached(hwnd, |c| &mut c.pinned, || self.query_pinned(hwnd))
    }

    fn query_pinned(&self, hwnd: WindowId) -> bool {
        (|| {
            let internal = self.internal.as_ref()?;
            let view = internal.view(hwnd)?;
            internal.pinned.get_for(6, view.0, 0i32) // IVirtualDesktopPinnedApps::IsViewPinned
        })() == Some(1)
    }

    pub fn has_window(&self, desktop: DesktopId, hwnd: WindowId) -> bool {
        self.window_desktop(hwnd) == Some(desktop) || self.is_pinned(hwnd)
    }

    /// Re-reads the current desktop; `windows` are consulted when the shell cannot be asked directly.
    /// Returns the previous desktop if it changed.
    pub fn update_current(&mut self, windows: impl Iterator<Item = WindowId>) -> Option<DesktopId> {
        let direct = self.internal.as_ref().and_then(Internal::current);
        let current = direct.or_else(|| {
            let mut on_current = windows.filter(|&w| self.is_on_current(w));
            on_current.find_map(|w| self.window_desktop(w))
        })?;
        (current != self.current).then(|| std::mem::replace(&mut self.current, current))
    }

    /// Whether desktops can be switched and windows moved between them.
    pub fn can_switch(&self) -> bool {
        self.internal.is_some()
    }

    /// All desktops in display order; empty when the shell interface is unavailable.
    pub fn ordered(&self) -> Vec<DesktopId> {
        self.internal.as_ref().map(|i| i.desktops().into_iter().map(|(d, _)| d).collect()).unwrap_or_default()
    }

    fn find(&self, desktop: DesktopId) -> Option<(&Internal, Com)> {
        let internal = self.internal.as_ref()?;
        let (_, com) = internal.desktops().into_iter().find(|(d, _)| *d == desktop)?;
        Some((internal, com))
    }

    pub fn switch_to(&self, desktop: DesktopId) -> bool {
        self.find(desktop).is_some_and(|(internal, com)| unsafe {
            let index = internal.layout.switch_desktop;
            if internal.layout.takes_monitor {
                let switch: unsafe extern "system" fn(Raw, isize, Raw) -> i32 = internal.manager.method(index);
                switch(internal.manager.0, 0, com.0) >= 0
            } else {
                let switch: unsafe extern "system" fn(Raw, Raw) -> i32 = internal.manager.method(index);
                switch(internal.manager.0, com.0) >= 0
            }
        })
    }

    pub fn move_window(&self, hwnd: WindowId, desktop: DesktopId) -> bool {
        (|| {
            let (internal, com) = self.find(desktop)?;
            let view = internal.view(hwnd)?;
            let move_view: unsafe extern "system" fn(Raw, Raw, Raw) -> i32 = unsafe { internal.manager.method(4) };
            Some(unsafe { move_view(internal.manager.0, view.0, com.0) >= 0 })
        })() == Some(true)
    }
}
