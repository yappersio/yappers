//! A data folder whose key is sealed by the OS key store, as every real one is.
//!
//! The workspace's test build keeps a folder's data key in the memory of the process that opened
//! it first (`hub_store::data_key::for_data_dir`), so no test touches the key store by accident.
//! A second process then reads the folder's database under a key of its own. These tests run the
//! command as processes of their own over one folder, so they seal its key first.

pub(crate) fn sealed() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path().to_path_buf();
    // Some of these tests run inside a runtime already.
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(hub_store::data_key::unlock_or_create(&folder))
            .unwrap();
    })
    .join()
    .unwrap();
    directory
}
