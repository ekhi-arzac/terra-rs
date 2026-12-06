use crate::Error;
use bytes::{BufMut, BytesMut};
use std::collections::{BTreeMap, BTreeSet};
use terraria_binary::{Reader, put_string};

pub(crate) const BESTIARY_SECTION: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BestiaryState {
    pub kills: BTreeMap<String, i32>,
    pub sights: BTreeSet<String>,
    pub chats: BTreeSet<String>,
}

impl BestiaryState {
    pub(crate) fn read(data: &[u8]) -> Result<Self, Error> {
        let mut r = Reader(data);
        let kills = (0..records(&mut r, 5)?)
            .map(|_| Ok((r.string()?.to_owned(), r.i32()?)))
            .collect::<Result<_, Error>>()?;
        let sights = read_ids(&mut r)?;
        let chats = read_ids(&mut r)?;
        if !r.0.is_empty() {
            return Err(Error::Invalid("bestiary section length"));
        }
        Ok(Self {
            kills,
            sights,
            chats,
        })
    }

    pub(crate) fn write(&self, out: &mut BytesMut) -> Result<(), Error> {
        write_count(out, self.kills.len())?;
        for (id, count) in &self.kills {
            put_string(out, id);
            out.put_i32_le(*count);
        }
        for entries in [&self.sights, &self.chats] {
            write_count(out, entries.len())?;
            for id in entries {
                put_string(out, id);
            }
        }
        Ok(())
    }
}

fn read_ids(r: &mut Reader<'_>) -> Result<BTreeSet<String>, Error> {
    (0..records(r, 1)?)
        .map(|_| Ok(r.string()?.to_owned()))
        .collect()
}

fn records(r: &mut Reader<'_>, min_bytes: usize) -> Result<usize, Error> {
    let count = usize::try_from(r.i32()?).map_err(|_| Error::Invalid("bestiary record count"))?;
    if count > 65_536 || count > r.0.len() / min_bytes {
        return Err(Error::Invalid("bestiary record count"));
    }
    Ok(count)
}

fn write_count(out: &mut BytesMut, count: usize) -> Result<(), Error> {
    if count > 65_536 {
        return Err(Error::Invalid("bestiary record count"));
    }
    out.put_i32_le(count as i32);
    Ok(())
}
