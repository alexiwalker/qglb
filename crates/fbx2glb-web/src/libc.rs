//! The parts of the C library that ufbx uses, since browsers have none.

use std::{
    alloc::{Layout, alloc, dealloc, realloc},
    ffi::{c_char, c_int, c_void},
};

macro_rules! maths {
    ($($name:ident = $of:ident ( $($x:ident),* );)*) => {$(
        #[unsafe(no_mangle)]
        extern "C" fn $name($($x: f64),*) -> f64 {
            libm::$of($($x),*)
        }
    )*};
}

maths! {
    ufbx_sqrt = sqrt(x);
    ufbx_sin = sin(x);
    ufbx_cos = cos(x);
    ufbx_tan = tan(x);
    ufbx_asin = asin(x);
    ufbx_acos = acos(x);
    ufbx_atan = atan(x);
    ufbx_atan2 = atan2(y, x);
    ufbx_pow = pow(x, y);
    ufbx_fmin = fmin(a, b);
    ufbx_fmax = fmax(a, b);
    ufbx_fabs = fabs(x);
    ufbx_copysign = copysign(x, y);
    ufbx_nextafter = nextafter(x, y);
    ufbx_rint = rint(x);
    ufbx_floor = floor(x);
    ufbx_ceil = ceil(x);
}

#[unsafe(no_mangle)]
extern "C" fn ufbx_isnan(x: f64) -> c_int {
    c_int::from(x.is_nan())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_strlen(text: *const c_char) -> usize {
    unsafe { std::ffi::CStr::from_ptr(text) }.count_bytes()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_memcpy(to: *mut u8, from: *const u8, count: usize) -> *mut u8 {
    unsafe { std::ptr::copy_nonoverlapping(from, to, count) };
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_memmove(to: *mut u8, from: *const u8, count: usize) -> *mut u8 {
    unsafe { std::ptr::copy(from, to, count) };
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_memset(to: *mut u8, value: c_int, count: usize) -> *mut u8 {
    unsafe { std::ptr::write_bytes(to, value as u8, count) };
    to
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_memchr(from: *const u8, value: c_int, count: usize) -> *const u8 {
    if count == 0 {
        return std::ptr::null();
    }
    let bytes = unsafe { std::slice::from_raw_parts(from, count) };
    match bytes.iter().position(|&byte| byte == value as u8) {
        Some(at) => &raw const bytes[at],
        None => std::ptr::null(),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_memcmp(a: *const u8, b: *const u8, count: usize) -> c_int {
    for i in 0..count {
        let (a, b) = unsafe { (*a.add(i), *b.add(i)) };
        if a != b {
            return c_int::from(a) - c_int::from(b);
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_strncmp(a: *const u8, b: *const u8, count: usize) -> c_int {
    for i in 0..count {
        let (a, b) = unsafe { (*a.add(i), *b.add(i)) };
        if a != b || a == 0 {
            return c_int::from(a) - c_int::from(b);
        }
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_strcmp(a: *const u8, b: *const u8) -> c_int {
    unsafe { ufbx_strncmp(a, b, usize::MAX) }
}

/// What C expects of any memory it is given.
fn layout(size: usize) -> Option<Layout> {
    Layout::from_size_align(size.max(1), 16).ok()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_malloc(size: usize) -> *mut c_void {
    layout(size).map_or(std::ptr::null_mut(), |layout| {
        unsafe { alloc(layout) }.cast()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_realloc(old: *mut c_void, from: usize, to: usize) -> *mut c_void {
    if old.is_null() {
        return unsafe { ufbx_malloc(to) };
    }
    let (Some(layout), Some(_)) = (layout(from), layout(to)) else {
        return std::ptr::null_mut();
    };
    unsafe { realloc(old.cast(), layout, to.max(1)) }.cast()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn ufbx_free(old: *mut c_void, size: usize) {
    if let Some(layout) = layout(size)
        && !old.is_null()
    {
        unsafe { dealloc(old.cast(), layout) };
    }
}
