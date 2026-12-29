use bineditor_tool_core::{C_ARRAY_LIMIT, Error, NoControl, encode_c_array, unsigned_value};
#[test]
fn unsigned_inspection() {
    let b = [0x12, 0x34, 0x56, 0x78];
    for (width, little, big) in [
        (1, 18, 18),
        (2, 0x3412, 0x1234),
        (4, 0x78563412, 0x12345678),
    ] {
        assert_eq!(unsigned_value(&b[..width], true), Some(little));
        assert_eq!(unsigned_value(&b[..width], false), Some(big));
    }
    assert_eq!(unsigned_value(&[255; 4], true), Some(u32::MAX));
    assert_eq!(unsigned_value(&b[..3], false), None);
}
#[test]
fn c_array_format() {
    assert_eq!(
        encode_c_array(&[0, 0x35, 0x46, 0xf7], &mut NoControl).unwrap(),
        "const unsigned char data[] = {0x00, 0x35, 0x46, 0xF7};"
    );
    for n in [1, 16, 17, 32, 33] {
        let bytes = (0..n).collect::<Vec<u8>>();
        let rows = bytes
            .chunks(16)
            .map(|row| {
                row.iter()
                    .map(|b| format!("0x{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .collect::<Vec<_>>();
        let body = if n > 16 {
            format!("\n    {}\n", rows.join(",\n    "))
        } else {
            rows[0].clone()
        };
        assert_eq!(
            encode_c_array(&bytes, &mut NoControl).unwrap(),
            format!("const unsigned char data[] = {{{body}}};")
        );
    }
    assert!(matches!(
        encode_c_array(&vec![0; C_ARRAY_LIMIT as usize + 1], &mut NoControl),
        Err(Error::ResourceLimit { .. })
    ));
}
