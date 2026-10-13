use std::io;

use super::*;

#[test]
fn linux_data_dir_ignores_empty_and_relative_xdg() {
    let home = tempfile::tempdir().unwrap();
    let expected = home.path().join(".local/share/iroh-hub");
    for xdg in [None, Some(Path::new("")), Some(Path::new("relative/data"))] {
        assert_eq!(
            linux_default_data_dir(xdg, Some(home.path())).unwrap(),
            expected
        );
    }
}

#[test]
fn linux_data_dir_uses_absolute_xdg() {
    let base = tempfile::tempdir().unwrap();
    assert_eq!(
        linux_default_data_dir(Some(base.path()), None).unwrap(),
        base.path().join("iroh-hub")
    );
}

#[test]
fn linux_data_dir_without_absolute_home_never_uses_cwd() {
    for home in [None, Some(Path::new("")), Some(Path::new("relative/home"))] {
        assert_eq!(
            linux_default_data_dir(None, home).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
