use super::*;

#[test]
fn parses_known_messages() {
    let reg = build_registry();
    // A healthy template should hand us hundreds of messages.
    assert!(reg.by_name.len() > 300, "only parsed {} messages", reg.by_name.len());

    // ChatFromViewer is Low 80, which comes out as 0xFFFF0050.
    let cfv = reg.by_name("ChatFromViewer").expect("ChatFromViewer");
    assert_eq!(cfv.frequency, Frequency::Low);
    assert_eq!(cfv.id, 0xFFFF_0050);
    assert!(cfv.zerocoded);

    // PacketAck is Fixed 0xFFFFFFFB and not zerocoded.
    let ack = reg.by_name("PacketAck").expect("PacketAck");
    assert_eq!(ack.frequency, Frequency::Fixed);
    assert_eq!(ack.id, 0xFFFF_FFFB);
    assert!(!ack.zerocoded);

    // AgentUpdate lives at High 4.
    let au = reg.by_name("AgentUpdate").expect("AgentUpdate");
    assert_eq!(au.frequency, Frequency::High);
    assert_eq!(au.id, 4);

    // Looking it back up by id round-trips to the same message.
    assert_eq!(reg.by_id(0xFFFF_0050).unwrap().name, "ChatFromViewer");
}

/// The bundled template is the grid's current one: it knows the newest
/// message and the block the newest change added to an old one.
#[test]
fn the_template_is_the_current_one() {
    let reg = build_registry();
    let pad = reg.by_name("GameControlData").expect("GameControlData");
    assert_eq!((pad.frequency, pad.id), (Frequency::High, 33));
    let rez = reg.by_name("RezScript").expect("RezScript");
    let last = rez.blocks.last().expect("blocks");
    assert_eq!((last.name.as_str(), last.quantity), ("NewScriptInfo", Quantity::Variable));
    assert_eq!(last.fields.len(), 1);
    assert_eq!((last.fields[0].name.as_str(), last.fields[0].ty), ("TemplateID", FieldType::Uuid));
}

/// The parser skips what it cannot read - a message with an unknown
/// frequency, a field of an unknown type - and takes an unknown block
/// quantity for Single. None of that may happen to the bundled template:
/// one skipped field shifts every field after it.
#[test]
fn nothing_in_the_template_is_skipped_or_guessed() {
    let toks = tokenize(TEMPLATE_SRC);
    let (mut depth, mut messages) = (0usize, 0usize);
    for (i, tok) in toks.iter().enumerate() {
        match tok {
            Tok::LBrace => {
                depth += 1;
                let words: Vec<&str> = toks[i + 1..]
                    .iter()
                    .map_while(|t| if let Tok::Word(w) = t { Some(w.as_str()) } else { None })
                    .collect();
                match depth {
                    1 => {
                        messages += 1;
                        assert!(words.len() >= 5, "message header {words:?}");
                        assert!(matches!(words[1], "High" | "Medium" | "Low" | "Fixed"), "frequency of {words:?}");
                        assert!(parse_number(words[2]).is_some(), "number of {words:?}");
                    }
                    2 => match words.get(1) {
                        Some(&"Single") | Some(&"Variable") => {}
                        Some(&"Multiple") => {
                            assert!(words.get(2).is_some_and(|n| n.parse::<u16>().is_ok()), "count of block {words:?}")
                        }
                        _ => panic!("quantity of block {words:?}"),
                    },
                    3 => assert!(
                        words.len() >= 2 && field_type(words[1], words.get(2).and_then(|n| parse_number(n))).is_some(),
                        "type of field {words:?}"
                    ),
                    _ => panic!("nested deeper than a field: {words:?}"),
                }
            }
            Tok::RBrace => depth -= 1,
            Tok::Word(_) => {}
        }
    }
    assert_eq!(depth, 0, "unbalanced braces");
    let reg = build_registry();
    assert_eq!(messages, reg.by_name.len(), "every message is in the registry under its own name");
    assert_eq!(messages, reg.by_id.len(), "and under its own number");
}

/// A field of variable length says how many bytes its length takes, one or
/// two. Anything else is no type at all - which the test above then finds
/// in the template - where a number left out used to be taken for one.
#[test]
fn a_variable_field_has_a_length_of_one_byte_or_two() {
    assert_eq!(field_type("Variable", Some(1)), Some(FieldType::VarLen(1)));
    assert_eq!(field_type("Variable", Some(2)), Some(FieldType::VarLen(2)));
    for other in [None, Some(0), Some(3), Some(4), Some(258)] {
        assert_eq!(field_type("Variable", other), None, "{other:?}");
    }
}

/// The messages the template reserves for the event queue are marked, and
/// only those: a copy of one arriving by UDP is dropped on this mark.
#[test]
fn marks_the_messages_udp_may_not_carry() {
    let reg = build_registry();
    for name in ["TeleportFinish", "CrossedRegion", "EnableSimulator", "OpenCircuit"] {
        assert!(reg.by_name(name).expect(name).udp_blacklisted, "{name}");
    }
    for name in ["ChatFromSimulator", "TeleportStart", "TeleportLocal", "RegionHandshake", "PacketAck"] {
        assert!(!reg.by_name(name).expect(name).udp_blacklisted, "{name}");
    }
}

/// Every message the frontend circuit handles (MSG_META in sl-packet.js) has
/// to exist in the registry, or else the Rust engine can't replace it.
#[test]
fn registry_covers_all_frontend_messages() {
    let reg = build_registry();
    const NEEDED: &[&str] = &[
        "AcceptCallingCard", "ActivateGroup", "AgentAlertMessage", "AgentDataUpdate",
        "AgentDataUpdateRequest", "AgentGroupDataUpdate", "AgentMovementComplete",
        "AgentUpdate", "AlertMessage", "AvatarNotesUpdate", "AvatarPickerRequest",
        "AvatarPropertiesRequest", "ChatFromSimulator", "ChatFromViewer",
        "ClassifiedInfoRequest", "CoarseLocationUpdate", "CompleteAgentMovement",
        "CompletePingCheck", "ConfirmEnableSimulator", "CrossedRegion",
        "DataHomeLocationReply", "DataHomeLocationRequest", "DeclineCallingCard",
        "DirFindQuery", "DirPlacesQuery", "DisableSimulator", "EconomyDataRequest",
        "EnableSimulator", "FeatureDisabled", "GenericMessage", "GroupProfileRequest",
        "GroupRoleDataRequest", "GroupTitleUpdate", "GroupTitlesRequest", "HealthMessage",
        "ImprovedInstantMessage", "JoinGroupReply", "JoinGroupRequest", "KickUser",
        "KillChildAgents", "LeaveGroupReply", "LeaveGroupRequest", "LoadURL", "LogoutReply",
        "LogoutRequest", "MapBlockReply", "MapBlockRequest", "MapItemReply", "MapItemRequest",
        "MapLayerReply", "MapNameRequest", "MeanCollisionAlert", "MoneyBalanceReply",
        "MoneyBalanceRequest", "MoneyTransferRequest", "OfferCallingCard",
        "OfflineNotification", "OnlineNotification", "PacketAck", "ParcelInfoReply",
        "ParcelInfoRequest", "ParcelProperties", "ParcelPropertiesRequest",
        "ParcelPropertiesRequestByID", "ParcelPropertiesUpdate", "RegionHandshake",
        "RegionHandshakeReply", "ScriptAnswerYes", "ScriptControlChange", "ScriptDialog",
        "ScriptDialogReply", "ScriptQuestion", "ScriptTeleportRequest",
        "SimulatorViewerTimeMessage", "StartLure", "StartPingCheck", "SystemKickUser",
        "TeleportCancel", "TeleportFailed", "TeleportFinish", "TeleportLandmarkRequest",
        "TeleportLocal", "TeleportLocationRequest", "TeleportLureRequest", "TeleportProgress",
        "TeleportStart", "TerminateFriendship", "UUIDNameReply", "UUIDNameRequest",
        "UseCircuitCode", "ViewerFrozenMessage",
    ];
    let missing: Vec<&str> = NEEDED.iter().copied().filter(|m| reg.by_name(m).is_none()).collect();
    assert!(missing.is_empty(), "registry missing frontend messages: {missing:?}");
}
