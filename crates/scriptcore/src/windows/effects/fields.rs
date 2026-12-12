//! Typed UI property table shared by layout input, script reads and script writes.

use super::*;

pub(super) const FADE: u32 = 0x6f2b_6d2c;
pub(super) const GLIDE: u32 = 0xcf2b_2ad4;
pub(super) const INFLATE: u32 = 0x4f3d_af02;
pub(super) const MODULATE: u32 = 0x2f8b_bb4d;
pub(super) const ROTATE: u32 = 0xcf2b_2ad5;
pub(super) const GLOW: u32 = 0xa03b_e1de;
pub(super) const GROW: u32 = 0x03ec_1bf4;
pub(super) const CONTROLLER: u32 = 0x0823_9c4e;
pub(super) const STATIC_ROTATE: u32 = 0x037d_7402;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Target {
    Fade([f32; 2]),
    Glide([f32; 2]),
    Inflate(f32),
    Modulate([u32; 2]),
    Glow([u32; 2]),
    Rotate { axis: [f32; 3], angle: f32 },
    Grow([f32; 4]),
    Controller,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::windows) struct EffectFields {
    pub(super) class: u32,
    pub(super) target: Target,
    pub(super) duration: f32,
    pub(super) delay: f32,
    pub(super) end_delay: f32,
    pub(super) trigger: u32,
    pub(super) interpolation: u32,
    pub(super) ease_in: f32,
    pub(super) ease_out: f32,
    pub(super) damping: f32,
    pub(super) repeat: bool,
    pub(super) repeat_mode: u32,
    pub(super) group: u32,
}

enum Field<'a> {
    Float(&'a mut f32),
    Point(&'a mut [f32; 2]),
    Rect(&'a mut [f32; 4]),
    Word(&'a mut u32),
    Flag(&'a mut bool),
}

impl EffectFields {
    pub(in crate::windows) fn new(class: u32) -> Option<Self> {
        let target = match class {
            FADE => Target::Fade([1.0, 0.0]),
            GLIDE => Target::Glide([0.0; 2]),
            INFLATE => Target::Inflate(1.0),
            MODULATE => Target::Modulate([u32::MAX; 2]),
            GLOW => Target::Glow([u32::MAX; 2]),
            ROTATE | STATIC_ROTATE => Target::Rotate {
                axis: [0.0, 1.0, 0.0],
                angle: if class == ROTATE { 45.0 } else { 0.0 },
            },
            GROW => Target::Grow([0.0; 4]),
            CONTROLLER => Target::Controller,
            _ => return None,
        };
        Some(Self {
            class,
            target,
            duration: 0.0,
            delay: 0.0,
            end_delay: 0.0,
            trigger: 1,
            interpolation: 0,
            ease_in: 0.0,
            ease_out: 0.0,
            damping: 0.1,
            repeat: false,
            repeat_mode: 0,
            group: 0,
        })
    }

    fn field(&mut self, property: u32) -> Option<Field<'_>> {
        use Field::*;
        if self.class != STATIC_ROTATE {
            match property {
                0x4f2b_0001 => return Some(Word(&mut self.trigger)),
                0x4f2b_000a => return Some(Word(&mut self.group)),
                _ if self.class == CONTROLLER => return None,
                EFFECT_TIME_PROPERTY => return Some(Float(&mut self.duration)),
                0x4f2b_0008 => return Some(Float(&mut self.delay)),
                0x4f2b_0009 => return Some(Float(&mut self.end_delay)),
                0x4f2b_0002 => return Some(Word(&mut self.interpolation)),
                0x4f2b_0003 => return Some(Float(&mut self.ease_in)),
                0x4f2b_0004 => return Some(Float(&mut self.ease_out)),
                0x4f2b_0005 => return Some(Float(&mut self.damping)),
                0x4f2b_0006 => return Some(Flag(&mut self.repeat)),
                0x4f2b_0007 => return Some(Word(&mut self.repeat_mode)),
                _ => {}
            }
        }
        Some(match (&mut self.target, property) {
            (Target::Fade(pair), 0x2a6d_0000..=0x2a6d_0001) => {
                Float(&mut pair[(property & 1) as usize])
            }
            (Target::Glide(point), 0x4f2c_0000) => Point(point),
            (Target::Inflate(scale), 0x4f2c_0000) => Float(scale),
            (Target::Modulate(pair), 0x4f2c_0000..=0x4f2c_0001)
            | (Target::Glow(pair), 0xa03b_e100..=0xa03b_e101) => {
                Word(&mut pair[(property & 1) as usize])
            }
            (Target::Rotate { angle, .. }, 0x4f2c_0103) => Float(angle),
            (Target::Rotate { axis, .. }, 0x4f2c_0100..=0x4f2c_0102) => {
                Float(&mut axis[(property & 3) as usize])
            }
            (Target::Grow(rect), 0x2a6d_0000) => Rect(rect),
            _ => return None,
        })
    }

    pub(in crate::windows) fn parse(&mut self, id: u32, text: &str) -> Option<()> {
        match self.field(id) {
            Some(Field::Float(value)) => *value = text.parse().ok()?,
            Some(Field::Point(value)) => *value = components(text)?,
            Some(Field::Rect(value)) => *value = components(text)?,
            Some(Field::Word(value)) => {
                *value = number(text.as_bytes())
                    .or_else(|| text.parse::<i32>().ok().map(|v| v as u32))?;
            }
            Some(Field::Flag(value)) => {
                *value = match text {
                    "true" | "True" | "1" => true,
                    "false" | "False" | "0" => false,
                    _ => return None,
                }
            }
            // Layout classes ignore unrelated fields.
            None => {}
        }
        Some(())
    }

    pub(super) fn read(mut self, property: u32) -> Option<PropertyValue> {
        Some(match self.field(property)? {
            Field::Float(value) => PropertyValue::Float(*value),
            Field::Point(value) => PropertyValue::Point(*value),
            Field::Rect(value) => PropertyValue::Rect(*value),
            Field::Word(value) => PropertyValue::Unsigned(*value),
            Field::Flag(value) => PropertyValue::Unsigned(u32::from(*value)),
        })
    }

    pub(super) fn write(&mut self, property: u32, value: PropertyValue) -> bool {
        match (self.field(property), value) {
            (Some(Field::Float(slot)), PropertyValue::Float(value)) => *slot = value,
            (Some(Field::Point(slot)), PropertyValue::Point(value)) => *slot = value,
            (Some(Field::Rect(slot)), PropertyValue::Rect(value)) => *slot = value,
            (Some(Field::Word(slot)), PropertyValue::Unsigned(value)) => *slot = value,
            (Some(Field::Flag(slot)), PropertyValue::Unsigned(value)) => *slot = value as u8 != 0,
            (None, _) => {}
            _ => return false,
        }
        true
    }
}

fn components<const N: usize>(text: &str) -> Option<[f32; N]> {
    let mut items = text.split(',');
    let mut values = [0.0; N];
    for slot in &mut values {
        *slot = items.next()?.trim().parse().ok()?;
    }
    items.next().is_none().then_some(values)
}
