/// Object dictionary generated from an EDS by canopen-host.
pub fn object_dictionary() -> canopen_rs::ObjectDictionary<17> {
    let mut od = canopen_rs::ObjectDictionary::new();
    od.insert(
        canopen_rs::Address::new(0x1000, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x00000000),
            access: canopen_rs::AccessType::Const,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1001, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned8(0x00),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1017, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned16(0x03e8),
            access: canopen_rs::AccessType::Rw,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1018, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned8(0x04),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1018, 0x01),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x00000000),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1018, 0x02),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x00000000),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1018, 0x03),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x00000000),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1018, 0x04),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x00000000),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1800, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned8(0x05),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1800, 0x01),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x40000180),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1800, 0x02),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned8(0xfe),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1800, 0x05),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned16(0x0014),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1a00, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned8(0x02),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1a00, 0x01),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x20000020),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x1a00, 0x02),
        canopen_rs::Entry {
            value: canopen_rs::Value::Unsigned32(0x20010020),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x2000, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Real32(0.03f32),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od.insert(
        canopen_rs::Address::new(0x2001, 0x00),
        canopen_rs::Entry {
            value: canopen_rs::Value::Real32(0.024f32),
            access: canopen_rs::AccessType::Ro,
        },
    )
    .unwrap();
    od
}
