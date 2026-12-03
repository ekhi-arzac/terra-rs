use crate::{
    Packet,
    wire::{Error, Reader},
};
use bytes::{BufMut, BytesMut};

pub const BANNER_TYPES: usize = 293;
pub const BANNER_MODULE: u16 = 11;

fn checked_id(banner: i16) -> Result<i16, Error> {
    if (1..BANNER_TYPES as i16).contains(&banner) {
        Ok(banner)
    } else {
        Err(Error::Invalid("banner ID"))
    }
}

pub(crate) fn read_packet(r: &mut Reader<'_>, from_client: bool) -> Result<Packet, Error> {
    Ok(match (r.byte()?, from_client) {
        (0, false) => Packet::BannerState(Box::new(BannerState::read(r)?)),
        (1, false) => Packet::BannerKills {
            banner: checked_id(r.i16()?)?,
            count: r.i32()?,
        },
        (2, false) => Packet::BannerClaimCount {
            banner: checked_id(r.i16()?)?,
            count: r.u16()?,
        },
        (3, true) => Packet::BannerClaim {
            banner: checked_id(r.i16()?)?,
            count: r.u16()?,
        },
        (4, false) => Packet::BannerClaimResult {
            banner: checked_id(r.i16()?)?,
            count: r.u16()?,
            granted: r.byte()? != 0,
        },
        _ => return Err(Error::Invalid("banner message direction or subtype")),
    })
}

pub(crate) fn write_update_header(w: &mut BytesMut, subtype: u8, banner: i16) -> Result<(), Error> {
    w.put_u16_le(BANNER_MODULE);
    w.put_u8(subtype);
    w.put_i16_le(checked_id(banner)?);
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BannerState {
    pub kills: [i32; BANNER_TYPES],
    pub claimable: [u16; BANNER_TYPES],
}
impl Default for BannerState {
    fn default() -> Self {
        Self {
            kills: [0; BANNER_TYPES],
            claimable: [0; BANNER_TYPES],
        }
    }
}
impl BannerState {
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        if r.i16()? != BANNER_TYPES as i16 {
            return Err(Error::Invalid("banner full state"));
        }
        let kills = r.i32s()?;
        if r.i16()? != BANNER_TYPES as i16 {
            return Err(Error::Invalid("banner claim count"));
        }
        let claimable = r.i16s::<BANNER_TYPES>()?.map(|v| v as u16);
        Ok(Self { kills, claimable })
    }
    pub(crate) fn write(&self, out: &mut BytesMut) {
        out.put_u8(0);
        out.put_i16_le(BANNER_TYPES as i16);
        for &n in &self.kills {
            out.put_i32_le(n);
        }
        out.put_i16_le(BANNER_TYPES as i16);
        for &n in &self.claimable {
            out.put_u16_le(n);
        }
    }
}
