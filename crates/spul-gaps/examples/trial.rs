use std::{fs, path::Path, time::{Duration, Instant}};
fn main() {
    let root = std::env::args().nth(1).unwrap();
    let link = Path::new(&root).join("made-here.js");
    println!("may make a file link: {:?}", std::os::windows::fs::symlink_file("one.js", &link));
    let _ = fs::remove_file(&link);
    let copy = spul_gaps::copy::Copy::of(Path::new(&root), Instant::now() + Duration::from_secs(60)).unwrap();
    println!("copy at {}", copy.root().display());
    for name in ["two.js", "three.js", "shared.js", "lost.js", "dir/x.js"] {
        let at = copy.root().join(name);
        println!("{name}: link {:?}, reads {:?}", fs::symlink_metadata(&at).map(|m| m.file_type().is_symlink()), fs::read_to_string(&at));
    }
    copy.write("one.js", "new").unwrap();
    for name in ["two.js", "three.js"] {
        assert_eq!(fs::read_to_string(copy.root().join(name)).unwrap(), "new");
    }
    copy.write("shared.js", "new").unwrap();
    assert_eq!(fs::read_to_string(Path::new(&root).join("shared.js")).unwrap(), "shared");
    assert_eq!(fs::read_to_string(copy.root().join("dir/x.js")).unwrap(), "x");
    let place = copy.root().to_path_buf();
    drop(copy);
    assert!(!place.exists());
    println!("ALL GOOD");
}
