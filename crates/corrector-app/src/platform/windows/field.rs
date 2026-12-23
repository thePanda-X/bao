use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::Ole::SafeArrayDestroy;
use windows::Win32::System::Variant::VT_BOOL;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{
    ES_PASSWORD, GUITHREADINFO, GWL_STYLE, GetGUIThreadInfo, GetWindowLongW,
};
use windows::core::BSTR;

use super::focus::{Focus, class_name};
use crate::Result;
use crate::platform::Bounds;

const CONNECTION_TIMEOUT_MS: u32 = 500;
const TRANSACTION_TIMEOUT_MS: u32 = 1000;

/// UI Automation.
pub struct FieldReader {
    automation: IUIAutomation2,
}

impl FieldReader {
    pub fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            automation.SetConnectionTimeout(CONNECTION_TIMEOUT_MS)?;
            automation.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS)?;
            Ok(Self { automation })
        }
    }

    pub fn is_correctable(&self, focus: Focus) -> Result<bool> {
        if is_native_password_box(focus.control()) {
            return Ok(false);
        }
        let element = unsafe { self.automation.GetFocusedElement() }?;
        if flag(&element, UIA_IsPasswordPropertyId)? != Some(false) {
            return Ok(false);
        }

        let has_value =
            || Ok::<_, windows::core::Error>(flag(&element, UIA_IsValuePatternAvailablePropertyId)? == Some(true));
        let is_read_only =
            || Ok::<_, windows::core::Error>(flag(&element, UIA_ValueIsReadOnlyPropertyId)? != Some(false));
        let control_type = unsafe { element.CurrentControlType() }?;
        Ok(if control_type == UIA_EditControlTypeId {
            true
        } else if control_type == UIA_WindowControlTypeId || control_type == UIA_PaneControlTypeId {
            // All an app says about itself when it does not, or not yet, describe the field inside.
            false
        } else if control_type == UIA_DocumentControlTypeId {
            // A browser reports the whole page when no field has focus.
            !is_web_content(&element) || (has_value()? && !is_read_only()?)
        } else {
            // Rich web editors are plain groups with text and no value. Drop-downs and buttons have no text.
            flag(&element, UIA_IsTextPatternAvailablePropertyId)? == Some(true) && !(has_value()? && is_read_only()?)
        })
    }

    pub fn text_before_caret(&self, length: usize) -> Result<Option<String>> {
        let answer = unsafe { self.automation.GetFocusedElement() }
            .and_then(|element| text_before_caret(&element, length as i32));
        match answer {
            Err(error) if error.code().0 as u32 == UIA_E_TIMEOUT => Err(error.into()),
            // Whatever else goes wrong only means that this kind of field cannot tell.
            answer => Ok(answer.ok().flatten()),
        }
    }
}

impl From<RECT> for Bounds {
    fn from(RECT { left, top, right, bottom }: RECT) -> Self {
        Self { left, top, right, bottom }
    }
}

fn system_caret(focus: Focus) -> Option<Bounds> {
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(focus.thread(), &mut info) }.ok()?;
    let caret = info.rcCaret;
    let mut corner = POINT { x: caret.left, y: caret.top };
    if caret.bottom <= caret.top || !unsafe { ClientToScreen(info.hwndCaret, &mut corner) }.as_bool() {
        return None;
    }
    let (width, height) = (caret.right - caret.left, caret.bottom - caret.top);
    Some(Bounds { left: corner.x, top: corner.y, right: corner.x + width, bottom: corner.y + height })
}

fn text_before_caret(element: &IUIAutomationElement, length: i32) -> windows::core::Result<Option<String>> {
    unsafe {
        let text: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId)?;
        let selection = text.GetSelection()?;
        if selection.Length()? == 0 {
            return Ok(None);
        }
        let range = selection.GetElement(0)?;
        let is_empty =
            range.CompareEndpoints(TextPatternRangeEndpoint_Start, &range, TextPatternRangeEndpoint_End)? == 0;
        if !is_empty {
            return Ok(Some(String::new()));
        }
        range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -length)?;
        Ok(Some(range.GetText(-1)?.to_string()))
    }
}

impl FieldReader {
    pub fn caret_bounds(&self, focus: Focus) -> Option<Bounds> {
        system_caret(focus).or_else(|| {
            let element = unsafe { self.automation.GetFocusedElement() }.ok()?;
            let caret = self.last_character(&element).ok().flatten();
            caret.or_else(|| unsafe { element.CurrentBoundingRectangle() }.ok().map(Bounds::from))
        })
    }

    /// The right edge of the last visible character before the caret. An empty range has no place of its own.
    fn last_character(&self, element: &IUIAutomationElement) -> windows::core::Result<Option<Bounds>> {
        unsafe {
            let text: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId)?;
            let selection = text.GetSelection()?;
            if selection.Length()? == 0 {
                return Ok(None);
            }
            // Spaces at the end of a line often have no place either.
            for back in 1..=3 {
                let range = selection.GetElement(0)?.Clone()?;
                range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -back)?;
                if let Some(last) = self.rectangles(&range)?.into_iter().rfind(|r| r.right > r.left && r.bottom > r.top)
                {
                    return Ok(Some(Bounds { left: last.right, ..last.into() }));
                }
            }
            Ok(None)
        }
    }

    fn rectangles(&self, range: &IUIAutomationTextRange) -> windows::core::Result<Vec<RECT>> {
        unsafe {
            let array = range.GetBoundingRectangles()?;
            if array.is_null() {
                return Ok(Vec::new());
            }
            let mut first = std::ptr::null_mut();
            let count = self.automation.SafeArrayToRectNativeArray(array, &mut first);
            let _ = SafeArrayDestroy(array);
            let count = count?.max(0) as usize;
            let rectangles =
                if first.is_null() { Vec::new() } else { std::slice::from_raw_parts(first, count).to_vec() };
            CoTaskMemFree(Some(first.cast()));
            Ok(rectangles)
        }
    }
}

fn is_native_password_box(control: HWND) -> bool {
    let class = class_name(control).to_ascii_lowercase();
    (class.contains("edit") || class.contains("textbox"))
        && unsafe { GetWindowLongW(control, GWL_STYLE) } & ES_PASSWORD != 0
}

fn is_web_content(element: &IUIAutomationElement) -> bool {
    let framework = unsafe { element.CurrentFrameworkId() }.unwrap_or(BSTR::new()).to_string();
    matches!(framework.as_str(), "Chrome" | "Gecko")
}

/// `None` if the field does not know. A conversion would turn that into false.
fn flag(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> windows::core::Result<Option<bool>> {
    let value = unsafe { element.GetCurrentPropertyValue(property) }?;
    let content = unsafe { &value.Anonymous.Anonymous };
    Ok((content.vt == VT_BOOL).then(|| unsafe { content.Anonymous.boolVal }.as_bool()))
}
