use crate::error::Result;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

/// Implementación nativa del algoritmo QuickXorHash de Microsoft OneDrive / SharePoint.
/// Referencia oficial: https://learn.microsoft.com/en-us/onedrive/developer/code-snippets/quickxorhash
pub struct QuickXorHash {
    data: [u64; 3],
    length_so_far: u64,
    shift_so_far: usize,
}

const WIDTH_IN_BITS: usize = 160;
const SHIFT: usize = 11;

impl QuickXorHash {
    pub fn new() -> Self {
        Self {
            data: [0u64; 3],
            length_so_far: 0,
            shift_so_far: 0,
        }
    }

    pub fn update(&mut self, input: &[u8]) {
        let mut current_shift = self.shift_so_far;
        let vector_array_index_max = WIDTH_IN_BITS / 64; // 2

        for &byte in input {
            let vector_index = current_shift / 64;
            let bit_offset = current_shift % 64;
            let shifted = (byte as u64) << bit_offset;

            self.data[vector_index] ^= shifted;

            // Si los 8 bits cruzan el límite de 64 bits o el límite de 160 bits
            if bit_offset > 56 {
                let overflow_bits = (byte as u64) >> (64 - bit_offset);
                let next_index = vector_index + 1;
                if next_index <= vector_array_index_max {
                    self.data[next_index] ^= overflow_bits;
                }
            }

            // En el tercer u64 (índice 2), solo los primeros 32 bits pertenecen al hash de 160 bits.
            // Cualquier bit que desborde más allá del bit 31 (bit 159 total) hace wrap-around al índice 0.
            let wrap = self.data[2] >> 32;
            if wrap != 0 {
                self.data[0] ^= wrap;
                self.data[2] &= 0x0000_0000_FFFF_FFFF;
            }

            current_shift += SHIFT;
            if current_shift >= WIDTH_IN_BITS {
                current_shift -= WIDTH_IN_BITS;
            }
        }

        self.shift_so_far = current_shift;
        self.length_so_far = self.length_so_far.wrapping_add(input.len() as u64);
    }

    pub fn finalize(self) -> [u8; 20] {
        let mut rgb = [0u8; 20];
        rgb[0..8].copy_from_slice(&self.data[0].to_le_bytes());
        rgb[8..16].copy_from_slice(&self.data[1].to_le_bytes());
        rgb[16..20].copy_from_slice(&(self.data[2] as u32).to_le_bytes());

        // XOR de la longitud del archivo en los últimos 8 bytes (little-endian)
        let len_bytes = self.length_so_far.to_le_bytes();
        for i in 0..8 {
            rgb[12 + i] ^= len_bytes[i];
        }

        rgb
    }

    pub fn finalize_base64(self) -> String {
        BASE64.encode(self.finalize())
    }
}

impl Default for QuickXorHash {
    fn default() -> Self {
        Self::new()
    }
}

/// Calcula QuickXorHash (Base64) de un archivo local leyendo por bloques de 64 KB.
pub fn file_quickxorhash(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = QuickXorHash::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_base64())
}

/// Calcula SHA-256 en hexadecimal (mayúsculas, formato Microsoft Graph) de un archivo local.
#[allow(dead_code)]
pub fn file_sha256_hex(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02X}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quickxorhash_empty() {
        let h = QuickXorHash::new();
        assert_eq!(h.finalize_base64(), "AAAAAAAAAAAAAAAAAAAAAAAAAAA=");
    }

    /// Implementación de referencia bit-a-bit de la especificación QuickXorHash de Microsoft.
    fn reference_quickxorhash(input: &[u8]) -> String {
        let mut bits = [0u8; 160];
        let mut shift = 0usize;
        for &byte in input {
            for b in 0..8 {
                let bit = (byte >> b) & 1;
                bits[(shift + b) % 160] ^= bit;
            }
            shift = (shift + 11) % 160;
        }
        let mut out = [0u8; 20];
        for i in 0..160 {
            if bits[i] != 0 {
                out[i / 8] |= 1 << (i % 8);
            }
        }
        let len_bytes = (input.len() as u64).to_le_bytes();
        for i in 0..8 {
            out[12 + i] ^= len_bytes[i];
        }
        BASE64.encode(out)
    }

    #[test]
    fn quickxorhash_matches_reference_spec() {
        let samples: &[&[u8]] = &[
            b"",
            b"a",
            b"Hello, World!",
            b"The quick brown fox jumps over the lazy dog",
            &[0xAB; 257],
        ];
        for sample in samples {
            let mut h = QuickXorHash::new();
            // Probar también actualización en múltiples chunks
            let mid = sample.len() / 2;
            h.update(&sample[..mid]);
            h.update(&sample[mid..]);
            assert_eq!(h.finalize_base64(), reference_quickxorhash(sample));
        }
    }
}
