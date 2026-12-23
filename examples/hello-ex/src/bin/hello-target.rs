#[repr(C)]
struct Fixture {
    value: u64,
}

fn main() {
    std::hint::black_box(Fixture { value: 42 });
    std::thread::sleep(std::time::Duration::from_secs(60));
}
