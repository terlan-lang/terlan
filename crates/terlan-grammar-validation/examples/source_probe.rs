//! Reports complete source recognition, including refutable pattern islands.
#[cfg(feature = "canonical-program")]
fn main() {
    let mut accepted = 0;
    let mut rejected = 0;
    for path in std::env::args().skip(1) {
        let source = std::fs::read_to_string(&path).expect("read source");
        match terlan_source_parser::parse_source(&source) {
            Ok(_) => {
                accepted += 1;
                println!("PASS {path}");
            }
            Err(error) => {
                rejected += 1;
                println!("FAIL {path}: {error}");
            }
        }
    }
    println!("Accepted {accepted}; rejected {rejected}");
    if rejected > 0 {
        std::process::exit(1);
    }
}
#[cfg(not(feature = "canonical-program"))]
fn main() {
    panic!("enable canonical-program");
}
