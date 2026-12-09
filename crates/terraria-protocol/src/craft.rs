use crate::{Error, wire::Reader};
use bytes::{BufMut, BytesMut};

pub const CRAFT_MODULE: u16 = 12;
const MAX_INGREDIENTS: usize = 64;
const MAX_CHESTS: usize = 8000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CraftIngredient {
    pub item_or_group: i32,
    pub amount: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChestCraft {
    pub ingredients: Vec<CraftIngredient>,
    pub chests: Vec<i32>,
}

fn read_7bit(r: &mut Reader<'_>) -> Result<i32, Error> {
    let mut value = 0u32;
    for shift in (0..35).step_by(7) {
        let part = r.byte()?;
        if shift == 28 && part > 15 {
            break;
        }
        value |= u32::from(part & 0x7f) << shift;
        if part < 128 {
            return Ok(value as i32);
        }
    }
    Err(Error::Invalid("craft 7-bit integer"))
}

fn write_7bit(out: &mut BytesMut, value: i32) {
    let mut value = value as u32;
    while value >= 128 {
        out.put_u8((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.put_u8(value as u8);
}

fn count(r: &mut Reader<'_>, limit: usize, element_size: usize) -> Result<usize, Error> {
    let count = usize::try_from(read_7bit(r)?).map_err(|_| Error::Invalid("craft list count"))?;
    if count > limit || count > r.0.len() / element_size {
        return Err(Error::Invalid("craft list count"));
    }
    Ok(count)
}

impl ChestCraft {
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let ingredients = (0..count(r, MAX_INGREDIENTS, 5)?)
            .map(|_| {
                let item_or_group = r.i32()?;
                let amount = read_7bit(r)?;
                if amount <= 0 {
                    return Err(Error::Invalid("craft ingredient amount"));
                }
                Ok(CraftIngredient {
                    item_or_group,
                    amount,
                })
            })
            .collect::<Result<_, Error>>()?;
        let chests = (0..count(r, MAX_CHESTS, 1)?)
            .map(|_| read_7bit(r))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            ingredients,
            chests,
        })
    }

    pub(crate) fn write(&self, out: &mut BytesMut) -> Result<(), Error> {
        if self.ingredients.len() > MAX_INGREDIENTS || self.chests.len() > MAX_CHESTS {
            return Err(Error::Invalid("craft list count"));
        }
        out.put_u16_le(CRAFT_MODULE);
        write_7bit(out, self.ingredients.len() as i32);
        for ingredient in &self.ingredients {
            if ingredient.amount <= 0 {
                return Err(Error::Invalid("craft ingredient amount"));
            }
            out.put_i32_le(ingredient.item_or_group);
            write_7bit(out, ingredient.amount);
        }
        write_7bit(out, self.chests.len() as i32);
        for &chest in &self.chests {
            write_7bit(out, chest);
        }
        Ok(())
    }
}
