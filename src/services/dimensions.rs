/// Dimensi embedding yang didukung. Setiap dimensi punya tabel vektor
/// `rag_chunk_vectors_<dim>` dengan index HNSW. Nilai ini juga dijaga CHECK
/// constraint di tabel `rag_embedding_spaces`.
pub const SUPPORTED_EMBEDDING_DIMENSIONS: [i32; 4] = [384, 768, 1024, 1536];

/// Validasi dimensi terhadap allowlist. Nama tabel SQL nanti hanya dibentuk
/// dari konstanta ini, tidak pernah dari input pengguna.
pub fn is_supported_dimension(dim: i32) -> bool {
    SUPPORTED_EMBEDDING_DIMENSIONS.contains(&dim)
}

/// Nama tabel vektor untuk dimensi tertentu. `None` bila dimensi tidak
/// didukung (mencegah interpolasi nilai arbitrer ke SQL).
pub fn vector_table_for_dimension(dim: i32) -> Option<&'static str> {
    match dim {
        384 => Some("rag_chunk_vectors_384"),
        768 => Some("rag_chunk_vectors_768"),
        1024 => Some("rag_chunk_vectors_1024"),
        1536 => Some("rag_chunk_vectors_1536"),
        _ => None,
    }
}

/// Nama tabel vektor yang aman untuk dimensi valid.
pub fn vector_table(dim: i32) -> Result<&'static str, String> {
    vector_table_for_dimension(dim).ok_or_else(|| {
        format!(
            "dimensi embedding {dim} tidak didukung (allowlist: {:?})",
            SUPPORTED_EMBEDDING_DIMENSIONS
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimension_allowlist() {
        assert!(is_supported_dimension(1536));
        assert!(is_supported_dimension(384));
        assert!(!is_supported_dimension(2048));
        assert!(!is_supported_dimension(0));
        assert_eq!(vector_table(768).unwrap(), "rag_chunk_vectors_768");
        assert!(vector_table(999).is_err());
    }
}
