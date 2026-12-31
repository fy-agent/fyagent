#![cfg(test)]
use super::*;

const HELLO_ACTION: UserHelperAction = UserHelperAction::CodexMsixInstall;
const PINNED_PACKAGE: PinnedPackageIdentity = PinnedPackageIdentity::new(
    0x0102_0304_0506_0708,
    0x1112_1314_1516_1718,
    0x2122_2324_2526_2728,
);

#[test]
fn exact_wire_codes_are_stable_and_unique() {
    assert_eq!(PROTOCOL_VERSION, 4);
    assert_eq!(
        HelperErrorCode::ALL.map(HelperErrorCode::wire_code),
        [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
            25, 26, 27, 28, 29, 30,
        ]
    );
    assert_eq!(encode_frame(&hello()).unwrap(), [3, 0, 0, 0, 4, 5, 1]);
    assert_eq!(
        encode_frame(&HelperMessage::Started {
            package: PINNED_PACKAGE,
        })
        .unwrap(),
        [
            26, 0, 0, 0, 4, 1, 8, 7, 6, 5, 4, 3, 2, 1, 24, 23, 22, 21, 20, 19, 18, 17, 40, 39, 38,
            37, 36, 35, 34, 33,
        ]
    );
    assert_eq!(
        encode_frame(&HelperMessage::Progress { completed: 42 }).unwrap(),
        [3, 0, 0, 0, 4, 2, 42]
    );
    assert_eq!(
        encode_frame(&HelperMessage::Success).unwrap(),
        [2, 0, 0, 0, 4, 3]
    );
}

#[test]
fn every_message_and_error_enum_round_trips() {
    let mut messages = vec![
        hello(),
        HelperMessage::Hello {
            action: UserHelperAction::AgentExeInstall(crate::cli::AgentInstallerProduct::QoderWork),
        },
        HelperMessage::Hello {
            action: UserHelperAction::AgentExeInstall(crate::cli::AgentInstallerProduct::TraeWork),
        },
        HelperMessage::Hello {
            action: UserHelperAction::AgentExeInstall(crate::cli::AgentInstallerProduct::WorkBuddy),
        },
        HelperMessage::Hello {
            action: UserHelperAction::AgentExeInstall(crate::cli::AgentInstallerProduct::OpenCode),
        },
        HelperMessage::Started {
            package: PINNED_PACKAGE,
        },
        HelperMessage::Progress { completed: 0 },
        HelperMessage::Progress { completed: 50 },
        HelperMessage::Progress { completed: 100 },
        HelperMessage::Success,
        HelperMessage::Hello {
            action: UserHelperAction::GrokTool {
                action: crate::grok::GrokToolAction::Observe,
                expected_owner: None,
            },
        },
        HelperMessage::ToolResult(ToolOperationResult {
            detected: true,
            normalized_version: Some("1.2.3".to_owned()),
            owner: Some(crate::grok::GrokOwner::Native),
            outcome: crate::grok::GrokOutcome::Observed,
            npm_destination: None,
        }),
    ];
    messages.extend(HelperErrorCode::ALL.map(HelperMessage::error));

    for message in messages {
        let encoded = encode_frame(&message).expect("known message must encode");
        assert!(encoded.len() <= MAX_FRAME_BYTES);
        assert_eq!(decode_frame(&encoded).unwrap(), message);
    }
}

#[test]
fn maximum_error_message_fits_the_absolute_frame_bound() {
    let message = HelperMessage::Error {
        code: HelperErrorCode::DeploymentFailed,
        message: "x".repeat(MAX_ERROR_MESSAGE_BYTES),
    };
    let encoded = encode_frame(&message).expect("maximum message must fit");
    assert_eq!(
        encoded.len(),
        FRAME_LENGTH_BYTES + 5 + MAX_ERROR_MESSAGE_BYTES
    );
    assert!(encoded.len() <= MAX_FRAME_BYTES);
    assert_eq!(decode_frame(&encoded).unwrap(), message);

    let oversized = HelperMessage::Error {
        code: HelperErrorCode::DeploymentFailed,
        message: "x".repeat(MAX_ERROR_MESSAGE_BYTES + 1),
    };
    assert_eq!(
        encode_frame(&oversized).unwrap_err(),
        ProtocolError::ErrorMessageTooLong
    );
}

#[test]
fn rejects_invalid_progress_on_encode_and_decode() {
    assert_eq!(
        encode_frame(&HelperMessage::Progress { completed: 101 }).unwrap_err(),
        ProtocolError::InvalidProgress
    );
    let invalid = [3, 0, 0, 0, PROTOCOL_VERSION, PROGRESS_KIND, 101];
    assert_eq!(
        decode_frame(&invalid).unwrap_err(),
        ProtocolError::InvalidProgress
    );
}

#[test]
fn rejects_unknown_versions_variants_and_error_codes() {
    assert_eq!(
        decode_frame(&[
            26,
            0,
            0,
            0,
            1,
            STARTED_KIND,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ])
        .unwrap_err(),
        ProtocolError::UnsupportedVersion
    );
    assert_eq!(
        decode_frame(&[2, 0, 0, 0, PROTOCOL_VERSION, 99]).unwrap_err(),
        ProtocolError::UnknownMessageKind
    );
    assert_eq!(
        decode_frame(&[6, 0, 0, 0, PROTOCOL_VERSION, ERROR_KIND, 99, 1, 0, b'x']).unwrap_err(),
        ProtocolError::UnknownErrorCode
    );
}

#[test]
fn rejects_short_truncated_trailing_and_oversized_frames() {
    assert_eq!(
        decode_frame(&[0, 0, 0]).unwrap_err(),
        ProtocolError::FrameTooShort
    );
    assert_eq!(
        decode_frame(&[2, 0, 0, 0, PROTOCOL_VERSION]).unwrap_err(),
        ProtocolError::TruncatedFrame
    );
    assert_eq!(
        decode_frame(&[
            26,
            0,
            0,
            0,
            PROTOCOL_VERSION,
            STARTED_KIND,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ])
        .unwrap_err(),
        ProtocolError::TrailingBytes
    );
    assert_eq!(
        decode_frame_length(((MAX_PAYLOAD_BYTES + 1) as u32).to_le_bytes()).unwrap_err(),
        ProtocolError::PayloadTooLarge
    );
}

#[test]
fn rejects_wrong_lengths_and_malformed_utf8() {
    assert_eq!(
        decode_frame(&[2, 0, 0, 0, PROTOCOL_VERSION, HELLO_KIND]).unwrap_err(),
        ProtocolError::InvalidMessageLength
    );
    assert_eq!(
        decode_frame(&[3, 0, 0, 0, PROTOCOL_VERSION, HELLO_KIND, 0]).unwrap_err(),
        ProtocolError::UnknownMessageKind
    );
    assert_eq!(
        decode_frame(&[3, 0, 0, 0, PROTOCOL_VERSION, STARTED_KIND, 0]).unwrap_err(),
        ProtocolError::InvalidMessageLength
    );
    let malformed = [6, 0, 0, 0, PROTOCOL_VERSION, ERROR_KIND, 1, 1, 0, 0xff];
    assert_eq!(
        decode_frame(&malformed).unwrap_err(),
        ProtocolError::InvalidUtf8
    );
}

#[test]
fn started_identity_requires_exact_fixed_width_little_endian_fields() {
    let message = HelperMessage::Started {
        package: PINNED_PACKAGE,
    };
    assert_eq!(
        decode_frame(&encode_frame(&message).unwrap()).unwrap(),
        message
    );

    let truncated = [
        25,
        0,
        0,
        0,
        PROTOCOL_VERSION,
        STARTED_KIND,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    assert_eq!(
        decode_frame(&truncated).unwrap_err(),
        ProtocolError::InvalidMessageLength
    );

    let encoded = encode_frame(&message).unwrap();
    assert_eq!(
        &encoded[6..14],
        &PINNED_PACKAGE.volume_serial().to_le_bytes()
    );
    assert_eq!(&encoded[14..22], &PINNED_PACKAGE.file_index().to_le_bytes());
    assert_eq!(&encoded[22..30], &PINNED_PACKAGE.size().to_le_bytes());
}

#[test]
fn rejects_empty_or_control_character_error_text() {
    for message in ["", "   ", "line one\nline two", "prefix\0suffix"] {
        assert!(encode_frame(&HelperMessage::Error {
            code: HelperErrorCode::DeploymentFailed,
            message: message.to_owned(),
        })
        .is_err());
    }
}

#[test]
fn deployment_hresult_mapping_keeps_package_in_use_and_downgrade_distinct() {
    let cases = [
        (0x8007_3D02_u32 as i32, HelperErrorCode::PackageInUse),
        (0x8007_3D06_u32 as i32, HelperErrorCode::PackageDowngrade),
        (0x8007_3CFF_u32 as i32, HelperErrorCode::DeploymentBlocked),
        (0x8007_3CF3_u32 as i32, HelperErrorCode::DependencyMissing),
        (0x800B_0100_u32 as i32, HelperErrorCode::SignatureInvalid),
        (0x8007_3CF0_u32 as i32, HelperErrorCode::DeploymentFailed),
        (0x8008_0205_u32 as i32, HelperErrorCode::PackageInvalid),
        (0x8123_4567_u32 as i32, HelperErrorCode::DeploymentFailed),
    ];
    for (hresult, expected) in cases {
        assert_eq!(helper_error_code_for_deployment_hresult(hresult), expected);
    }
}

fn started() -> HelperMessage {
    HelperMessage::Started {
        package: PINNED_PACKAGE,
    }
}

fn hello() -> HelperMessage {
    HelperMessage::Hello {
        action: HELLO_ACTION,
    }
}

fn admit(sequence: &mut HelperProtocolSequence) {
    assert_eq!(
        sequence.accept(hello()),
        Ok(HelperProtocolAction::Hello(HELLO_ACTION))
    );
    sequence
        .mark_control_sent()
        .expect("control follows authenticated hello");
    assert_eq!(
        sequence.accept(started()),
        Ok(HelperProtocolAction::Started(PINNED_PACKAGE))
    );
    sequence
        .mark_admitted()
        .expect("admission follows exact bridge identity proof");
}

#[test]
fn sequence_requires_hello_control_started_and_admission_in_order() {
    let mut sequence = HelperProtocolSequence::default();
    assert_eq!(
        sequence.accept(started()),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );

    let mut sequence = HelperProtocolSequence::default();
    assert_eq!(
        sequence.mark_control_sent(),
        Err(ProtocolSequenceError::ControlOutOfOrder)
    );
    assert_eq!(
        sequence.mark_admitted(),
        Err(ProtocolSequenceError::AdmissionOutOfOrder)
    );
    assert_eq!(
        sequence.accept(hello()),
        Ok(HelperProtocolAction::Hello(HELLO_ACTION))
    );
    assert_eq!(
        sequence.accept(hello()),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );
    assert_eq!(
        sequence.accept(started()),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );
    sequence.mark_control_sent().unwrap();
    assert_eq!(
        sequence.accept(started()),
        Ok(HelperProtocolAction::Started(PINNED_PACKAGE))
    );
    assert_eq!(
        sequence.accept(HelperMessage::Progress { completed: 0 }),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );
    sequence.mark_admitted().unwrap();
    assert_eq!(
        sequence.accept(HelperMessage::Progress { completed: 0 }),
        Ok(HelperProtocolAction::Progress(0))
    );
}

#[test]
fn sequence_allows_only_canonical_failure_before_started_or_admission() {
    for after_started in [false, true] {
        let mut sequence = HelperProtocolSequence::default();
        sequence.accept(hello()).unwrap();
        sequence.mark_control_sent().unwrap();
        if after_started {
            sequence.accept(started()).unwrap();
        }
        assert_eq!(
            sequence.accept(HelperMessage::error(HelperErrorCode::PackageInvalid)),
            Ok(HelperProtocolAction::Failure(
                HelperErrorCode::PackageInvalid
            ))
        );
        assert_eq!(
            sequence.terminal(),
            Some(HelperProtocolTerminal::Failure(
                HelperErrorCode::PackageInvalid
            ))
        );
    }

    let mut before_control = HelperProtocolSequence::default();
    before_control.accept(hello()).unwrap();
    assert_eq!(
        before_control.accept(HelperMessage::error(HelperErrorCode::PackageInvalid)),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );

    let mut noncanonical = HelperProtocolSequence::default();
    noncanonical.accept(hello()).unwrap();
    noncanonical.mark_control_sent().unwrap();
    assert_eq!(
        noncanonical.accept(HelperMessage::Error {
            code: HelperErrorCode::PackageInvalid,
            message: "untrusted detail".to_owned(),
        }),
        Err(ProtocolSequenceError::NonCanonicalError)
    );
}

#[test]
fn sequence_requires_strict_progress_and_one_terminal() {
    let mut sequence = HelperProtocolSequence::default();
    admit(&mut sequence);
    assert_eq!(
        sequence.accept(HelperMessage::Progress { completed: 0 }),
        Ok(HelperProtocolAction::Progress(0))
    );
    assert_eq!(
        sequence.accept(HelperMessage::Progress { completed: 0 }),
        Err(ProtocolSequenceError::ProgressRegression)
    );
    assert_eq!(
        sequence.accept(HelperMessage::Progress { completed: 50 }),
        Ok(HelperProtocolAction::Progress(50))
    );
    assert_eq!(
        sequence.accept(HelperMessage::Success),
        Ok(HelperProtocolAction::Success)
    );
    assert_eq!(sequence.terminal(), Some(HelperProtocolTerminal::Success));
    assert_eq!(
        sequence.accept(HelperMessage::Success),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );
}

#[test]
fn grok_tool_result_is_a_distinct_terminal_from_empty_success() {
    let mut sequence = HelperProtocolSequence::default();
    sequence
        .accept(HelperMessage::Hello {
            action: UserHelperAction::GrokTool {
                action: crate::grok::GrokToolAction::Observe,
                expected_owner: None,
            },
        })
        .unwrap();
    sequence.mark_control_sent().unwrap();
    let started = sequence
        .accept(HelperMessage::Started {
            package: crate::grok::TOOL_OPERATION_STARTED_IDENTITY,
        })
        .unwrap();
    assert!(matches!(started, HelperProtocolAction::Started(_)));
    sequence.mark_admitted().unwrap();
    let result = ToolOperationResult {
        detected: false,
        normalized_version: None,
        owner: None,
        outcome: crate::grok::GrokOutcome::Observed,
        npm_destination: None,
    };
    assert_eq!(
        sequence.accept(HelperMessage::ToolResult(result.clone())),
        Ok(HelperProtocolAction::ToolResult(result.clone()))
    );
    assert_eq!(
        sequence.terminal(),
        Some(HelperProtocolTerminal::ToolSuccess(result))
    );
    assert_eq!(
        sequence.accept(HelperMessage::Success),
        Err(ProtocolSequenceError::UnexpectedMessage)
    );
}

#[test]
fn maximum_legal_sequence_is_exactly_104_messages() {
    let mut sequence = HelperProtocolSequence::default();
    admit(&mut sequence);
    for completed in 0..=100 {
        assert_eq!(
            sequence.accept(HelperMessage::Progress { completed }),
            Ok(HelperProtocolAction::Progress(completed))
        );
    }
    assert_eq!(
        sequence.accept(HelperMessage::Success),
        Ok(HelperProtocolAction::Success)
    );
    assert_eq!(MAX_PROTOCOL_MESSAGES, 104);
    assert_eq!(
        sequence.accept(HelperMessage::Success),
        Err(ProtocolSequenceError::MessageLimitExceeded)
    );
}

#[test]
fn tool_result_round_trips_bounded_npm_destination() {
    let result = ToolOperationResult::observed(true, Some(GrokOwner::Npm), Some("1.0.13".into()))
        .with_npm_destination(NpmDestinationObservation {
            prefix: r"D:\npm-prefix".into(),
            cache: r"E:\npm-cache".into(),
            temp: r"C:\Users\alice\AppData\Local\Temp".into(),
            npm_identity: r"C:\Program Files\nodejs\npm.cmd".into(),
            available_bytes: 4096,
        });
    let frame = encode_frame(&HelperMessage::ToolResult(result.clone())).expect("encode");
    assert!(frame.len() <= MAX_FRAME_BYTES);
    assert_eq!(
        decode_frame(&frame).expect("decode"),
        HelperMessage::ToolResult(result)
    );
    let v3_tool_result = [6, 0, 0, 0, 3, TOOL_RESULT_KIND, 0, 0, 0, 0];
    assert_eq!(
        decode_frame(&v3_tool_result).unwrap_err(),
        ProtocolError::UnsupportedVersion
    );
}

#[test]
fn maximum_tool_result_frame_round_trips_and_rejects_each_oversized_destination() {
    let result = ToolOperationResult::observed(
        true,
        Some(GrokOwner::Npm),
        Some("1".repeat(MAX_TOOL_VERSION_BYTES)),
    )
    .with_npm_destination(NpmDestinationObservation {
        prefix: "p".repeat(MAX_TOOL_DEST_BYTES),
        cache: "c".repeat(MAX_TOOL_DEST_BYTES),
        temp: "t".repeat(MAX_TOOL_DEST_BYTES),
        npm_identity: "n".repeat(MAX_TOOL_DEST_BYTES),
        available_bytes: u64::MAX,
    });
    let message = HelperMessage::ToolResult(result.clone());
    let encoded = encode_frame(&message).expect("maximum destination frame");
    assert_eq!(encoded.len(), MAX_FRAME_BYTES);
    assert_eq!(decode_frame(&encoded).unwrap(), message);
    for field in 0..4 {
        let mut oversized = result.clone();
        let destination = oversized.npm_destination.as_mut().unwrap();
        let value = match field {
            0 => &mut destination.prefix,
            1 => &mut destination.cache,
            2 => &mut destination.temp,
            _ => &mut destination.npm_identity,
        };
        value.push('x');
        assert_eq!(
            encode_frame(&HelperMessage::ToolResult(oversized)).unwrap_err(),
            ProtocolError::ErrorMessageTooLong
        );
    }
}
