use super::{PlannedRewrites, planned_metadata_sources, validate_metadata_source_apply_identity};
use crate::error::Error;
use crate::writer::maintenance::test_support::TestDirectory;

#[test]
fn validate_metadata_source_apply_identity_rejects_symlinked_archive() {
    let directory = TestDirectory::repository("apply-identity-symlink-archive");
    let archive_path = directory.path.join("data00000a.tar");
    let displaced = directory.path.join("outside.tar");
    std::fs::rename(&archive_path, &displaced).expect("move archive outside");
    std::os::unix::fs::symlink(&displaced, &archive_path).expect("plant symlink");

    let error = validate_metadata_source_apply_identity(&directory.path)
        .expect_err("apply_identity must reject symlinked archive");
    assert!(
        matches!(error, Error::InvalidFormat { .. }),
        "expected InvalidFormat, got {error:?}"
    );
}

#[test]
fn planned_metadata_sources_rejects_symlinked_archive() {
    let directory = TestDirectory::repository("planned-metadata-symlink-archive");
    let archive_path = directory.path.join("data00000a.tar");
    let displaced = directory.path.join("outside.tar");
    std::fs::rename(&archive_path, &displaced).expect("move archive outside");
    std::os::unix::fs::symlink(&displaced, &archive_path).expect("plant symlink");

    let error = planned_metadata_sources(
        &directory.path,
        PlannedRewrites {
            upgrades_manifest: false,
            segment_plan: None,
            residue_sweep: None,
            inherits_newest_archive: true,
            rewrites_journal: false,
        },
    )
    .expect_err("planned_metadata_sources must reject symlinked archive");
    assert!(
        matches!(error, Error::InvalidFormat { .. }),
        "expected InvalidFormat, got {error:?}"
    );
}
