//! HID descriptor and wire-format checks shared by firmware and host.

use docking::{
    DESCRIPTOR,
    reports::{
        DeserializedReport, HidReportPacket, deserialize_report,
        health::{Health, SystemState},
    },
};

fn report_ids(descriptor: &[u8]) -> Vec<u8> {
    let mut ids = Vec::new();
    let mut index = 0;
    while index < descriptor.len() {
        let prefix = descriptor[index];
        index += 1;
        if prefix == 0xfe {
            // Long item: size byte, tag byte, then data.
            let size = descriptor[index] as usize;
            index += 2 + size;
            continue;
        }
        let size = match prefix & 0x03 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        let item_type = (prefix >> 2) & 0x03;
        let tag = prefix >> 4;
        let data_start = index;
        if item_type == 0x01 && tag == 0x08 && size == 1 && index < descriptor.len() {
            ids.push(descriptor[index]);
        }
        index = data_start + size;
    }
    ids
}

#[test]
fn descriptor_has_unique_report_ids_and_health_report() {
    // The full descriptor must be larger than the old fixed 512-byte storage
    // and must contain report ID 12 for the additive health report.
    assert!(DESCRIPTOR.len() > 512, "descriptor unexpectedly short");
    assert!(
        DESCRIPTOR.windows(2).any(|window| window == [0x85, 12]),
        "health report ID missing from descriptor"
    );

    let ids = report_ids(&DESCRIPTOR);
    assert!(ids.contains(&4), "raw magnetometer report ID missing");
    assert!(ids.contains(&12), "health report ID missing");
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(ids.len(), unique.len(), "duplicate report IDs: {ids:?}");
    assert!(!ids.contains(&13), "unused status feature ID leaked in");
}

#[test]
fn health_report_round_trips() {
    let report = Health::new(
        SystemState::Degraded,
        0b00001,
        0b00010,
        0b00100,
        0b01000,
        true,
    );
    let packet = HidReportPacket::from(report);
    let bytes = packet.wire_bytes();
    assert_eq!(bytes.len(), 1 + 6);
    assert_eq!(bytes[0], 12);

    let decoded = match deserialize_report(bytes) {
        Some(DeserializedReport::Health(decoded)) => decoded,
        other => panic!("expected health report, got {other:?}"),
    };
    assert_eq!(decoded, report);
    assert_eq!(decoded.system(), Ok(SystemState::Degraded));
    assert_eq!(decoded.fault_mask, 0b00001);
    assert_eq!(decoded.suspect_mask, 0b00010);
    assert_eq!(decoded.saturated_mask, 0b00100);
    assert_eq!(decoded.sustained_saturation_mask, 0b01000);
    assert!(decoded.is_verified());

    // A truncated payload must not panic or decode as a different report.
    assert!(deserialize_report(&bytes[..bytes.len() - 1]).is_none());
}
