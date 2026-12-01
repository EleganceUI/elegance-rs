//! Design tokens: named values of colors, fills, opacities, lengths, font sizes, font weights and
//! shadows (`elg::TokenSet`, `elg::DesignTokens`).
//!
//! Elegance has a default token set. A [`TokenSet`] replaces some of its tokens, or adds tokens of
//! your own, for the views below a view ([`View::tokens`](crate::View::tokens)) or for an
//! environment ([`EnvironmentValues::set_tokens`]); [`EnvironmentValues::token_color`] and its
//! siblings read a token by name, for the color scheme of the environment. As the other calls of
//! this crate do, they panic with Elegance's usage error when the call is misused (a malformed or
//! unknown name, a token of another kind, a value out of range).

use std::ptr::NonNull;

use elegance_sys as sys;

use crate::color::Color;
use crate::environment::EnvironmentValues;
use crate::error;
use crate::ffi as cffi;

/// One layer of a fill token: a color drawn over the layers below it, at an opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillLayer {
    /// The layer's color, which may have an alpha of its own.
    pub color: Color,
    /// From 0 to 1; multiplies the color's alpha.
    pub opacity: f32,
}

impl FillLayer {
    /// A layer of `color` at full opacity.
    pub fn new(color: Color) -> Self {
        Self { color, opacity: 1.0 }
    }
    fn c(self) -> sys::ElgFillLayer {
        sys::ElgFillLayer { color: self.color.c(), opacity: self.opacity }
    }
}

/// The value of a shadow token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TokenShadow {
    /// The shadow's offset in x, in points.
    pub x: f32,
    /// The shadow's offset in y, in points.
    pub y: f32,
    /// The shadow's blur radius, in points.
    pub blur: f32,
    /// The shadow's color.
    pub color: Color,
    /// From 0 to 1; multiplies the color's alpha.
    pub opacity: f32,
}

impl Default for TokenShadow {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, blur: 0.0, color: Color::BLACK, opacity: 1.0 }
    }
}

impl TokenShadow {
    fn c(self) -> sys::ElgTokenShadow {
        sys::ElgTokenShadow { x: self.x, y: self.y, blur: self.blur, color: self.color.c(), opacity: self.opacity }
    }
}

/// A set of tokens: names and values that an app gives to replace the default tokens or to add
/// tokens of its own. A name has lowercase letters, digits, `_` and `.`, with parts that are not
/// empty and separated by `.`. The name of a token that the default token set has gets a value of
/// the same kind; any other name has `app` for its first part.
///
/// Each method adds one token, with one value for both color schemes or (the `_pair` methods)
/// with a value for each of them, light then dark.
///
/// # Panics
///
/// A method panics with Elegance's usage error if the name is malformed, is of a token of another
/// kind, is neither a default token's nor starts with `app`, or is already in the set, or if the
/// value is out of range. The set is as it was then. Copies are independent. A set can't be sent
/// to another thread:
///
/// ```compile_fail
/// fn is_send<T: Send>() {}
/// is_send::<elegance::TokenSet>();
/// ```
pub struct TokenSet {
    ptr: NonNull<sys::ElgTokenSet>,
}

impl Default for TokenSet {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for TokenSet {
    fn clone(&self) -> Self {
        let ptr = unsafe { sys::elg_token_set_clone(self.ptr.as_ptr()) };
        error::check();
        Self { ptr: NonNull::new(ptr).expect("elegance: no token set") }
    }
}

impl Drop for TokenSet {
    fn drop(&mut self) {
        unsafe { sys::elg_token_set_free(self.ptr.as_ptr()) }
    }
}

impl std::fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenSet").finish_non_exhaustive()
    }
}

/// After a call that returns whether it succeeded: a failure is a usage error, which panics.
#[track_caller]
fn added(ok: bool) {
    error::check();
    assert!(ok, "elegance: a token operation failed without an error");
}

impl TokenSet {
    /// An empty set.
    #[track_caller]
    pub fn new() -> Self {
        let ptr = unsafe { sys::elg_token_set_new() };
        error::check();
        Self { ptr: NonNull::new(ptr).expect("elegance: no token set") }
    }

    pub(crate) fn as_ptr(&self) -> *mut sys::ElgTokenSet {
        self.ptr.as_ptr()
    }

    /// Adds a color token with `value` in both color schemes.
    #[track_caller]
    pub fn color(&mut self, name: &str, value: Color) -> &mut Self {
        let value = value.c();
        added(unsafe { sys::elg_token_set_add_color(self.as_ptr(), cffi::s(name), &value, std::ptr::null()) });
        self
    }

    /// Adds a color token with a color for each color scheme.
    #[track_caller]
    pub fn color_pair(&mut self, name: &str, light: Color, dark: Color) -> &mut Self {
        let (light, dark) = (light.c(), dark.c());
        added(unsafe { sys::elg_token_set_add_color(self.as_ptr(), cffi::s(name), &light, &dark) });
        self
    }

    /// Adds a fill token: `layers` from the bottom to the top, in both color schemes (at least
    /// one). A fill is read as the one color its layers make.
    #[track_caller]
    pub fn fill(&mut self, name: &str, layers: &[FillLayer]) -> &mut Self {
        let layers: Vec<_> = layers.iter().map(|layer| layer.c()).collect();
        added(unsafe {
            sys::elg_token_set_add_fill(self.as_ptr(), cffi::s(name), layers.as_ptr(), layers.len(), std::ptr::null(), 0)
        });
        self
    }

    /// Adds a fill token with layers for each color scheme (at least one each).
    #[track_caller]
    pub fn fill_pair(&mut self, name: &str, light: &[FillLayer], dark: &[FillLayer]) -> &mut Self {
        let light: Vec<_> = light.iter().map(|layer| layer.c()).collect();
        let dark: Vec<_> = dark.iter().map(|layer| layer.c()).collect();
        added(unsafe {
            sys::elg_token_set_add_fill(
                self.as_ptr(),
                cffi::s(name),
                light.as_ptr(),
                light.len(),
                dark.as_ptr(),
                dark.len(),
            )
        });
        self
    }

    /// Adds an opacity token (from 0 to 1) with `value` in both color schemes.
    #[track_caller]
    pub fn opacity(&mut self, name: &str, value: f32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_opacity(self.as_ptr(), cffi::s(name), value, std::ptr::null()) });
        self
    }

    /// Adds an opacity token with an opacity for each color scheme.
    #[track_caller]
    pub fn opacity_pair(&mut self, name: &str, light: f32, dark: f32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_opacity(self.as_ptr(), cffi::s(name), light, &dark) });
        self
    }

    /// Adds a length token, in points (a finite number), with `value` in both color schemes.
    #[track_caller]
    pub fn length(&mut self, name: &str, value: f32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_length(self.as_ptr(), cffi::s(name), value, std::ptr::null()) });
        self
    }

    /// Adds a length token with a length for each color scheme.
    #[track_caller]
    pub fn length_pair(&mut self, name: &str, light: f32, dark: f32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_length(self.as_ptr(), cffi::s(name), light, &dark) });
        self
    }

    /// Adds a font size token, in points (a finite number), with `value` in both color schemes.
    #[track_caller]
    pub fn font_size(&mut self, name: &str, value: f32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_font_size(self.as_ptr(), cffi::s(name), value, std::ptr::null()) });
        self
    }

    /// Adds a font size token with a size for each color scheme.
    #[track_caller]
    pub fn font_size_pair(&mut self, name: &str, light: f32, dark: f32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_font_size(self.as_ptr(), cffi::s(name), light, &dark) });
        self
    }

    /// Adds a font weight token (an integer from 100 to 900) with `value` in both color schemes.
    #[track_caller]
    pub fn font_weight(&mut self, name: &str, value: i32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_font_weight(self.as_ptr(), cffi::s(name), value, std::ptr::null()) });
        self
    }

    /// Adds a font weight token with a weight for each color scheme.
    #[track_caller]
    pub fn font_weight_pair(&mut self, name: &str, light: i32, dark: i32) -> &mut Self {
        added(unsafe { sys::elg_token_set_add_font_weight(self.as_ptr(), cffi::s(name), light, &dark) });
        self
    }

    /// Adds a shadow token with `value` in both color schemes.
    #[track_caller]
    pub fn shadow(&mut self, name: &str, value: TokenShadow) -> &mut Self {
        let value = value.c();
        added(unsafe { sys::elg_token_set_add_shadow(self.as_ptr(), cffi::s(name), &value, std::ptr::null()) });
        self
    }

    /// Adds a shadow token with a shadow for each color scheme.
    #[track_caller]
    pub fn shadow_pair(&mut self, name: &str, light: TokenShadow, dark: TokenShadow) -> &mut Self {
        let (light, dark) = (light.c(), dark.c());
        added(unsafe { sys::elg_token_set_add_shadow(self.as_ptr(), cffi::s(name), &light, &dark) });
        self
    }
}

/// Reads and replaces tokens. Each read is a tracked read, so a closure that makes one reruns when
/// the token or the color scheme changes.
///
/// # Panics
///
/// Each method panics with Elegance's usage error for a name that no token set has, for a token of
/// another kind than the reader's, and off the UI thread while an app runs; `set_tokens` also
/// panics for a token that an app added with another kind than it has in this environment, and
/// then sets nothing.
impl EnvironmentValues {
    /// Replaces tokens for everything inside (in an `EnvironmentModifier`): each token of `tokens`
    /// gets its value, every other token keeps its value. `tokens` is copied, so one set can be
    /// applied again.
    #[track_caller]
    pub fn set_tokens(&mut self, tokens: &TokenSet) {
        let copy = std::mem::ManuallyDrop::new(tokens.clone());
        unsafe { sys::elg_env_set_tokens(self.as_ptr(), copy.as_ptr()) };
        error::check();
    }

    /// Reads a color token, or a fill token as the one color that its layers make.
    #[track_caller]
    pub fn token_color(&self, name: &str) -> Color {
        let mut value = sys::ElgColor::default();
        added(unsafe { sys::elg_env_get_token_color(self.as_ptr(), cffi::s(name), &mut value) });
        Color::from_c(value)
    }

    /// Reads an opacity (from 0 to 1), a length or a font size token (in points).
    #[track_caller]
    pub fn token_number(&self, name: &str) -> f32 {
        let mut value = 0.0;
        added(unsafe { sys::elg_env_get_token_number(self.as_ptr(), cffi::s(name), &mut value) });
        value
    }

    /// Reads a font weight token: an integer from 100 to 900.
    #[track_caller]
    pub fn token_font_weight(&self, name: &str) -> i32 {
        let mut value = 0;
        added(unsafe { sys::elg_env_get_token_font_weight(self.as_ptr(), cffi::s(name), &mut value) });
        value
    }

    /// Reads a shadow token.
    #[track_caller]
    pub fn token_shadow(&self, name: &str) -> TokenShadow {
        let mut shadow = TokenShadow::default();
        let mut color = sys::ElgColor::default();
        added(unsafe {
            sys::elg_env_get_token_shadow(
                self.as_ptr(),
                cffi::s(name),
                &mut shadow.x,
                &mut shadow.y,
                &mut shadow.blur,
                &mut color,
                &mut shadow.opacity,
            )
        });
        shadow.color = Color::from_c(color);
        shadow
    }
}
