//! Synthetic source pad for coverage runs: reports the capability classes a
//! DualShock 4 lacks (relative axes, switches, misc events, input
//! properties), so the proxy's capability cloning is exercised end to end.
//! Placeholder identity only. Emits a slow event loop for ~20 seconds.
use evdev::{
    AbsInfo, AbsoluteAxisCode, AbsoluteAxisEvent, AttributeSet, BusType, InputEvent, InputId,
    KeyCode, KeyEvent, MiscCode, MiscEvent, PropType, RelativeAxisCode, RelativeAxisEvent,
    SwitchCode, SwitchEvent, UinputAbsSetup, VirtualDevice,
};
use std::{thread::sleep, time::Duration};

/// Builds the synthetic pad and emits events until the loop ends.
fn main() -> std::io::Result<()> {
    let keys: AttributeSet<KeyCode> =
        [KeyCode::BTN_SOUTH, KeyCode::BTN_EAST].iter().copied().collect();
    let rel: AttributeSet<RelativeAxisCode> = [
        RelativeAxisCode::REL_X,
        RelativeAxisCode::REL_Y,
        RelativeAxisCode::REL_WHEEL,
    ]
    .iter()
    .copied()
    .collect();
    let sw: AttributeSet<SwitchCode> = [SwitchCode::SW_LID, SwitchCode::SW_TABLET_MODE]
        .iter()
        .copied()
        .collect();
    let msc: AttributeSet<MiscCode> = [MiscCode::MSC_SERIAL, MiscCode::MSC_SCAN]
        .iter()
        .copied()
        .collect();
    let props: AttributeSet<PropType> = [PropType::POINTER, PropType::DIRECT]
        .iter()
        .copied()
        .collect();
    let mut dev = VirtualDevice::builder()?
        .name("Bubble Beam Synth Pad")
        .input_id(InputId::new(BusType::BUS_USB, 0x1234, 0x5678, 0))
        .with_keys(&keys)?
        .with_absolute_axis(&UinputAbsSetup::new(
            AbsoluteAxisCode::ABS_X,
            AbsInfo::new(0, 0, 255, 0, 0, 0),
        ))?
        .with_absolute_axis(&UinputAbsSetup::new(
            AbsoluteAxisCode::ABS_Y,
            AbsInfo::new(0, 0, 255, 0, 0, 0),
        ))?
        .with_relative_axes(&rel)?
        .with_switches(&sw)?
        .with_msc(&msc)?
        .with_properties(&props)?
        .build()?;
    println!("synth pad ready");
    for i in 0..80 {
        let on = i32::from(i % 2 == 0);
        let events: Vec<InputEvent> = vec![
            *KeyEvent::new(KeyCode::BTN_SOUTH, on),
            *RelativeAxisEvent::new(RelativeAxisCode::REL_X, 5),
            *RelativeAxisEvent::new(RelativeAxisCode::REL_WHEEL, on),
            *SwitchEvent::new(SwitchCode::SW_LID, on),
            *MiscEvent::new(MiscCode::MSC_SERIAL, i),
            *AbsoluteAxisEvent::new(AbsoluteAxisCode::ABS_X, (i * 3) % 256),
        ];
        dev.emit(&events)?;
        sleep(Duration::from_millis(250));
    }
    Ok(())
}
