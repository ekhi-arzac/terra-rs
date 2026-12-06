use crate::Error;
use bytes::{BufMut, BytesMut};
use terraria_binary::Reader;

pub const BESTIARY_MODULE: u16 = 4;
pub const MAX_BESTIARY_KILLS: u32 = 999_999_999;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BestiaryUpdate {
    Kills { npc: i16, count: u32 },
    Sight { npc: i16 },
    Chat { npc: i16 },
}

impl BestiaryUpdate {
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let subtype = r.byte()?;
        let npc = r.i16()?;
        match subtype {
            0 => {
                let mut count = 0;
                for shift in (0..35).step_by(7) {
                    let byte = r.byte()?;
                    if shift == 28 && byte > 7 {
                        break;
                    }
                    count |= u32::from(byte & 0x7f) << shift;
                    if byte < 128 {
                        if count <= MAX_BESTIARY_KILLS {
                            return Ok(Self::Kills { npc, count });
                        }
                        break;
                    }
                }
                Err(Error::Invalid("bestiary kill count"))
            }
            1 => Ok(Self::Sight { npc }),
            2 => Ok(Self::Chat { npc }),
            _ => Err(Error::Invalid("bestiary subtype")),
        }
    }

    pub(crate) fn write(self, out: &mut BytesMut) -> Result<(), Error> {
        if matches!(self, Self::Kills { count, .. } if count > MAX_BESTIARY_KILLS) {
            return Err(Error::Invalid("bestiary kill count"));
        }
        out.put_u16_le(BESTIARY_MODULE);
        match self {
            Self::Kills { npc, mut count } => {
                out.put_u8(0);
                out.put_i16_le(npc);
                while count >= 128 {
                    out.put_u8((count as u8 & 0x7f) | 0x80);
                    count >>= 7;
                }
                out.put_u8(count as u8);
            }
            Self::Sight { npc } => {
                out.put_u8(1);
                out.put_i16_le(npc);
            }
            Self::Chat { npc } => {
                out.put_u8(2);
                out.put_i16_le(npc);
            }
        }
        Ok(())
    }
}
