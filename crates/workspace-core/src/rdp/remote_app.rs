//! Receive-only RemoteApp graphics policy. No channel negotiation or launch support.
//! Keep one registry per connection and drop it on disconnect or graphics reset.

use std::collections::BTreeMap;

// Mirror the helper's live.c surface limits. Window orders can precede graphics.
const MAX_SURFACES: usize = 4;
const MAX_WINDOWS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingError {
    InvalidLength,
    InvalidWindow,
    InvalidSize,
    DuplicateId,
    Capacity,
    UnknownSurface,
    SizeMismatch,
    ConflictingMapping,
}

/// Unscaled MS-RDPEGFX RDPGFX_MAP_SURFACE_TO_WINDOW_PDU, excluding the header.
/// FreeRDP adapters can pass decoded fields directly to `new`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowMapping {
    surface: u16,
    window: u32,
    size: (u32, u32),
}

fn checked_size(width: u32, height: u32) -> Result<(u32, u32), MappingError> {
    if !(1..=2560).contains(&width) || !(1..=1600).contains(&height) {
        return Err(MappingError::InvalidSize);
    }
    Ok((width, height))
}

impl WindowMapping {
    pub fn new(surface: u16, id: u64, width: u32, height: u32) -> Result<Self, MappingError> {
        // Windowing Alternate Secondary Drawing Orders identify windows by UINT32.
        // Never truncate a graphics ID into a different registered window.
        let window = u32::try_from(id).map_err(|_| MappingError::InvalidWindow)?;
        if window == 0 {
            return Err(MappingError::InvalidWindow);
        }
        Ok(Self {
            surface,
            window,
            size: checked_size(width, height)?,
        })
    }

    pub fn decode_body(body: &[u8]) -> Result<Self, MappingError> {
        let Some((surface, rest)) = body.split_first_chunk() else {
            return Err(MappingError::InvalidLength);
        };
        let Some((window, rest)) = rest.split_first_chunk() else {
            return Err(MappingError::InvalidLength);
        };
        let Some((width, height)) = rest.split_first_chunk() else {
            return Err(MappingError::InvalidLength);
        };
        let height = height.try_into().map_err(|_| MappingError::InvalidLength)?;
        Self::new(
            u16::from_le_bytes(*surface),
            u64::from_le_bytes(*window),
            u32::from_le_bytes(*width),
            u32::from_le_bytes(height),
        )
    }
}

/// Conservative subset: one exact-size surface per known window. Never use the
/// primary desktop as a fallback when a mapping is missing or unsupported.
#[derive(Default)]
pub struct WindowRegistry {
    windows: BTreeMap<u32, Option<u16>>,
    surfaces: BTreeMap<u16, (u32, u32)>,
}

impl WindowRegistry {
    pub fn create_window(&mut self, id: u32) -> Result<(), MappingError> {
        if id == 0 {
            return Err(MappingError::InvalidWindow);
        }
        if self.windows.contains_key(&id) {
            return Err(MappingError::DuplicateId);
        }
        if self.windows.len() >= MAX_WINDOWS {
            return Err(MappingError::Capacity);
        }
        self.windows.insert(id, None);
        Ok(())
    }

    pub fn create_surface(&mut self, id: u16, width: u32, height: u32) -> Result<(), MappingError> {
        let size = checked_size(width, height)?;
        if self.surfaces.contains_key(&id) {
            return Err(MappingError::DuplicateId);
        }
        if self.surfaces.len() >= MAX_SURFACES {
            return Err(MappingError::Capacity);
        }
        self.surfaces.insert(id, size);
        Ok(())
    }

    /// On error the caller must stop presentation; no partial changes are made.
    pub fn bind(&mut self, mapping: WindowMapping) -> Result<(), MappingError> {
        let size = self
            .surfaces
            .get(&mapping.surface)
            .ok_or(MappingError::UnknownSurface)?;
        if *size != mapping.size {
            return Err(MappingError::SizeMismatch);
        }
        if self.windows.values().any(|id| *id == Some(mapping.surface)) {
            return Err(MappingError::ConflictingMapping);
        }
        let slot = self
            .windows
            .get_mut(&mapping.window)
            .ok_or(MappingError::InvalidWindow)?;
        if slot.is_some() {
            return Err(MappingError::ConflictingMapping);
        }
        *slot = Some(mapping.surface);
        Ok(())
    }

    pub fn surface_for(&self, window: u32) -> Option<u16> {
        self.windows.get(&window).copied().flatten()
    }

    pub fn delete_window(&mut self, id: u32) {
        // Retire old pixels too. Require a fresh surface before reusing the ID.
        if let Some(Some(surface)) = self.windows.remove(&id) {
            self.surfaces.remove(&surface);
        }
    }

    pub fn delete_surface(&mut self, id: u16) {
        self.surfaces.remove(&id);
        for slot in self.windows.values_mut() {
            if *slot == Some(id) {
                *slot = None;
            }
        }
    }
}
