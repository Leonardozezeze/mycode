use std::path::Path;

fn main() {
    let canopen = Path::new("src/csrc/third_party/CANopenNode");
    let port = Path::new("src/csrc/canopen_port");
    let od = port.join("od");
    println!("cargo:rerun-if-changed={}", canopen.display());
    println!("cargo:rerun-if-changed={}", port.display());

    let stack_sources = [
        "CANopen.c",
        "301/CO_ODinterface.c",
        "301/CO_NMT_Heartbeat.c",
        "301/CO_HBconsumer.c",
        "301/CO_Emergency.c",
        "301/CO_SDOserver.c",
        "301/CO_TIME.c",
        "301/CO_SYNC.c",
        "301/CO_PDO.c",
        "303/CO_LEDs.c",
        "storage/CO_storage.c",
    ];

    cc::Build::new()
        .std("c11")
        .define("CO_USE_GLOBALS", None)
        .define("CO_CONFIG_LSS", Some("0"))
        .include(canopen)
        .include(&port)
        .include(&od)
        .files(stack_sources.map(|source| canopen.join(source)))
        .file(port.join("CO_driver.c"))
        .file(od.join("OD.c"))
        .file(port.join("canopen_part.c"))
        .compile("canopennode");
}
