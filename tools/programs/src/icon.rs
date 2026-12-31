use std::path::Path;

use object::{
    LittleEndian,
    pe::{RT_GROUP_ICON, RT_ICON},
    read::pe::PeFile64,
};

use crate::{ProgramError, read};

const LOGO: &[u8] = include_bytes!("../../../crates/lustrum-app/icons/logo/lustrum.ico");

/// Fails unless the logo, in all its sizes, is the only icon of the program and has the number 1.
pub fn check_icon(program: &Path) -> Result<(), ProgramError> {
    let (numbers, images) = read(program, |data| {
        let icons = resources(data, RT_GROUP_ICON)?.into_iter();
        let images = resources(data, RT_ICON)?.into_iter();
        Ok((
            icons.map(|(number, _)| number).collect::<Vec<_>>(),
            images.map(|(_, image)| image.to_vec()).collect::<Vec<_>>(),
        ))
    })?;
    let header = 6 + 16 * images.len();
    if numbers == [1] && LOGO.get(header..) == Some(images.concat().as_slice()) {
        return Ok(());
    }
    Err(ProgramError::Icon {
        program: program.to_owned(),
        numbers,
    })
}

fn resources(program: &[u8], kind: u16) -> object::Result<Vec<(u16, &[u8])>> {
    let file = PeFile64::parse(program)?;
    let sections = file.section_table();
    let mut found = Vec::new();
    let Some(directory) = file.data_directories().resource_directory(program, &sections)? else {
        return Ok(found);
    };
    for entry in directory.root()?.entries {
        if entry.name_or_id().id() != Some(kind) {
            continue;
        }
        let Some(resources) = entry.data(directory)?.table() else {
            continue;
        };
        for resource in resources.entries {
            let (Some(number), Some(languages)) = (resource.name_or_id().id(), resource.data(directory)?.table())
            else {
                continue;
            };
            for language in languages.entries {
                let content = language.data(directory)?.data().and_then(|entry| {
                    let size = usize::try_from(entry.size.get(LittleEndian)).ok()?;
                    sections
                        .pe_data_at(program, entry.offset_to_data.get(LittleEndian))?
                        .get(..size)
                });
                found.extend(content.map(|content| (number, content)));
            }
        }
    }
    Ok(found)
}
