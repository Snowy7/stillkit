//! Describe a single Gaussian blur to Windows Composition. The compositor owns
//! the image and the filter. Only the standard deviation changes while dragging.
use std::sync::Mutex;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionEffectBrush, CompositionEffectSourceParameter, Compositor,
};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER};
use windows::Win32::Graphics::Direct2D::CLSID_D2D1GaussianBlur;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Result, implement};
use windows_collections::IVectorView;

const AMOUNT: &str = "Frost.StandardDeviation";

pub(super) fn create(
    compositor: &Compositor,
    host: &CompositionBackdropBrush,
) -> Result<CompositionEffectBrush> {
    let input = HSTRING::from("Backdrop");
    let blur: IGraphicsEffect = Gaussian {
        name: Mutex::new("Frost".into()),
        source: CompositionEffectSourceParameter::Create(&input)?.cast()?,
    }
    .into();
    let props = IVectorView::<HSTRING>::from(vec![AMOUNT.into()]);
    let factory = compositor.CreateEffectFactoryWithProperties(&blur, &props)?;
    let brush = factory.CreateBrush()?;
    brush.SetSourceParameter(&input, host)?;
    Ok(brush)
}

pub(super) fn update(brush: &CompositionEffectBrush, blur: f32) -> Result<()> {
    brush
        .Properties()?
        .InsertScalar(&AMOUNT.into(), blur.clamp(0.0, 250.0))
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Gaussian {
    name: Mutex<HSTRING>,
    source: IGraphicsEffectSource,
}

impl IGraphicsEffectSource_Impl for Gaussian_Impl {}
impl IGraphicsEffect_Impl for Gaussian_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
    fn SetName(&self, value: &HSTRING) -> Result<()> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = value.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Gaussian_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }
    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: Composition supplies a terminated property name and two writable outputs.
        unsafe {
            if name.as_wide() != windows::core::w!("StandardDeviation").as_wide() {
                return Err(E_INVALIDARG.into());
            }
            *index = 0;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(3)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(0.0)?.cast(),
            1 => PropertyValue::CreateUInt32(1)?.cast(), // Balanced sampling.
            2 => PropertyValue::CreateUInt32(1)?.cast(), // Clamp at edges rather than fading to transparent.
            _ => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        Ok(self.source.clone())
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}
