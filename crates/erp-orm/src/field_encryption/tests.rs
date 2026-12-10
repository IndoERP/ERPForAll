// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

use erp_registry::{AddonDescriptor, FieldDecl, ModelDecl, Registry, RegistryBuilder};

use super::*;

/// Two keys, `k2` seals; the bytes are fixed test values, never a deployment's keys.
const TWO_KEYS: &str = "# test keys\n\
    k2 AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=\n\
    \n\
    k1 AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\n";
const ONLY_K1: &str = "k1 AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\n";
const OTHER_K1: &str = "k1 AwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwM=\n";

fn keys(text: &str) -> FieldKeys {
    FieldKeys::parse(text).unwrap()
}

#[test]
fn a_sealed_value_opens_to_the_clear_text_and_does_not_contain_it() {
    let keys = keys(TWO_KEYS);
    let clear = "3201-0123-4567-CANARY";
    let envelope = keys
        .seal("hr.employee", "national_id", clear.as_bytes())
        .unwrap();
    assert!(
        !envelope.windows(clear.len()).any(|w| w == clear.as_bytes()),
        "the envelope holds the clear text"
    );
    assert_eq!(&envelope[..3], b"EF\x01");
    let opened = keys.open("hr.employee", "national_id", &envelope).unwrap();
    assert_eq!(opened.as_slice(), clear.as_bytes());
}

#[test]
fn every_seal_uses_a_new_nonce() {
    let keys = keys(TWO_KEYS);
    let a = keys.seal("m", "f", b"same").unwrap();
    let b = keys.seal("m", "f", b"same").unwrap();
    assert_ne!(a, b, "two seals of one value must differ");
}

#[test]
fn the_first_key_seals_and_every_key_opens() {
    let rotated = keys(TWO_KEYS);
    assert_eq!(rotated.sealing_id(), "k2");
    assert_eq!(rotated.ids().collect::<Vec<_>>(), ["k2", "k1"]);
    // a value sealed before the rotation (with k1 first) still opens after it
    let before = keys(ONLY_K1).seal("m", "f", b"old value").unwrap();
    assert_eq!(
        rotated.open("m", "f", &before).unwrap().as_slice(),
        b"old value"
    );
    // and a new value names k2
    let after = rotated.seal("m", "f", b"new value").unwrap();
    assert_eq!(&after[3..6], b"\x02k2");
}

#[test]
fn a_value_moved_to_another_field_or_model_does_not_open() {
    let keys = keys(TWO_KEYS);
    let envelope = keys.seal("hr.employee", "national_id", b"x").unwrap();
    for (model, field) in [
        ("hr.employee", "bank_account"),
        ("res.partner", "national_id"),
    ] {
        let error = keys.open(model, field, &envelope).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Database);
        assert!(
            error.message().contains("does not open"),
            "{}",
            error.message()
        );
    }
}

#[test]
fn altered_bytes_and_an_edited_key_id_are_refused() {
    let keys = keys(TWO_KEYS);
    let envelope = keys.seal("m", "f", b"value").unwrap();
    let mut flipped = envelope.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert!(keys.open("m", "f", &flipped).is_err());
    // k2 -> k1: the id is part of the associated data
    let mut renamed = envelope.clone();
    renamed[5] = b'1';
    let error = keys.open("m", "f", &renamed).unwrap_err();
    assert!(
        error.message().contains("does not open with the key 'k1'"),
        "{}",
        error.message()
    );
    assert!(
        keys.open("m", "f", &envelope[..envelope.len() - 1])
            .is_err()
    );
    assert!(keys.open("m", "f", &envelope[..20]).is_err());
}

#[test]
fn a_key_with_the_same_id_but_other_bytes_does_not_open() {
    let envelope = keys(ONLY_K1).seal("m", "f", b"value").unwrap();
    let error = keys(OTHER_K1).open("m", "f", &envelope).unwrap_err();
    assert!(
        error.message().contains("does not open"),
        "{}",
        error.message()
    );
}

#[test]
fn an_unknown_key_and_clear_text_are_refused_by_name() {
    let envelope = keys(TWO_KEYS).seal("m", "f", b"value").unwrap();
    let error = keys(ONLY_K1).open("m", "f", &envelope).unwrap_err();
    assert!(
        error.message().contains("sealed with the key 'k2'"),
        "{}",
        error.message()
    );
    let error = keys(ONLY_K1).open("m", "f", b"clear text").unwrap_err();
    assert!(
        error.message().contains("m.f is not an encrypted value"),
        "{}",
        error.message()
    );
    assert!(!error.message().contains("clear text"));
}

#[test]
fn cells_round_trip_and_null_stays_null() {
    let keys = keys(TWO_KEYS);
    assert_eq!(
        keys.seal_cell("m", "f", Storage::Str, Cell::Null).unwrap(),
        Cell::Null
    );
    let sealed = keys
        .seal_cell("m", "f", Storage::Str, Cell::Str("é".into()))
        .unwrap();
    assert!(matches!(sealed, Cell::Bytes(_)));
    assert_eq!(
        keys.open_cell("m", "f", Storage::Str, sealed).unwrap(),
        Cell::Str("é".into())
    );
    assert!(
        keys.seal_cell("m", "f", Storage::Str, Cell::Int(1))
            .is_err()
    );
}

/// The length of an envelope, for telling that it does not follow the value.
fn sealed_len(keys: &FieldKeys, storage: Storage, cell: Cell) -> usize {
    match keys.seal_cell("m", "f", storage, cell).unwrap() {
        Cell::Bytes(bytes) => bytes.len(),
        other => panic!("not an envelope: {other:?}"),
    }
}

#[test]
fn numbers_and_dates_round_trip_in_a_fixed_width() {
    let keys = keys(TWO_KEYS);
    let decimal = |text: &str| Cell::Decimal(text.parse().unwrap());
    let cases = [
        (
            Storage::Int,
            vec![
                Cell::Int(0),
                Cell::Int(-1),
                Cell::Int(i32::MAX),
                Cell::Int(i32::MIN),
            ],
        ),
        (
            Storage::Float,
            vec![
                Cell::Float(0.0),
                Cell::Float(-0.0),
                Cell::Float(1.0e-300),
                Cell::Float(f64::MAX),
            ],
        ),
        (
            Storage::Decimal,
            vec![
                decimal("0"),
                decimal("0.01"),
                decimal("-12345678901234567890.12345678"),
                // the scale is part of the value: 5.10 stays 5.10
                decimal("5.10"),
                decimal("79228162514264337593543950335"),
            ],
        ),
        (
            Storage::Date,
            vec![
                Cell::Date(Date::from_ymd(1, 1, 1).unwrap()),
                Cell::Date(Date::from_ymd(2026, 12, 9).unwrap()),
                Cell::Date(Date::from_ymd(9999, 12, 31).unwrap()),
            ],
        ),
    ];
    for (storage, cells) in cases {
        let mut lengths = Vec::new();
        for cell in cells {
            let sealed = keys.seal_cell("m", "f", storage, cell.clone()).unwrap();
            let opened = keys.open_cell("m", "f", storage, sealed).unwrap();
            match (&opened, &cell) {
                // -0.0 == 0.0: compare the bits
                (Cell::Float(a), Cell::Float(b)) => assert_eq!(a.to_bits(), b.to_bits()),
                // 5.10 == 5.1: compare the digits too
                (Cell::Decimal(a), Cell::Decimal(b)) => assert_eq!(a.to_string(), b.to_string()),
                _ => assert_eq!(opened, cell),
            }
            lengths.push(sealed_len(&keys, storage, cell));
        }
        lengths.dedup();
        assert_eq!(
            lengths.len(),
            1,
            "{storage:?}: an envelope's length follows the value"
        );
    }
    assert_eq!(
        keys.seal_cell("m", "f", Storage::Decimal, Cell::Null)
            .unwrap(),
        Cell::Null
    );
}

#[test]
fn a_value_of_another_type_is_refused_both_ways() {
    let keys = keys(TWO_KEYS);
    // a cache value that is not of the field's storage is never sealed
    assert!(
        keys.seal_cell("m", "f", Storage::Decimal, Cell::Int(1))
            .is_err()
    );
    assert!(
        keys.seal_cell("m", "f", Storage::Int, Cell::Str("1".into()))
            .is_err()
    );
    // a value sealed while the field was text does not open as a number, and the other way round
    let text = keys
        .seal_cell("m", "f", Storage::Str, Cell::Str("12".into()))
        .unwrap();
    let error = keys.open_cell("m", "f", Storage::Int, text).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Database);
    assert!(error.message().contains("m.f"), "{}", error.message());
    assert!(!error.message().contains("12"), "{}", error.message());
    let date = keys
        .seal_cell(
            "m",
            "f",
            Storage::Date,
            Cell::Date(Date::from_ymd(2026, 1, 1).unwrap()),
        )
        .unwrap();
    assert!(keys.open_cell("m", "f", Storage::Int, date).is_err());
}

#[test]
fn key_files_are_checked_without_echoing_their_content() {
    for (text, expected) in [
        ("", "holds no key"),
        ("# only a comment\n", "holds no key"),
        ("k1\n", "line 1 is not"),
        ("k1 AQEB extra\n", "line 1 is not"),
        (
            "bad/id AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\n",
            "line 1: a key id",
        ),
        ("k1 not-base64!\n", "line 1: the key is not valid base64"),
        ("k1 AQEBAQ==\n", "line 1: a key is 32 bytes"),
        (
            "k1 AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=\n\
             k1 AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=\n",
            "line 2: key id 'k1' is listed twice",
        ),
    ] {
        let error = FieldKeys::parse(text).unwrap_err();
        assert!(
            error.message().contains(expected),
            "{text:?}: {}",
            error.message()
        );
        assert!(!error.message().contains("AQEB"), "{}", error.message());
    }
}

#[test]
fn debug_shows_key_ids_only() {
    let shown = format!("{:?}", keys(TWO_KEYS));
    assert!(shown.contains("k2") && shown.contains("k1"), "{shown}");
    assert!(
        !shown.contains("AgIC") && !shown.contains("AQEB"),
        "{shown}"
    );
}

#[test]
fn the_fingerprint_ignores_comments_and_tells_key_sets_apart() {
    let a = keys(ONLY_K1).fingerprint();
    assert_eq!(a, keys(&format!("# note\n\n{ONLY_K1}")).fingerprint());
    assert_ne!(a, keys(OTHER_K1).fingerprint());
    assert_ne!(a, keys(TWO_KEYS).fingerprint());
}

static ADDON: AddonDescriptor = AddonDescriptor {
    name: "crypt_test",
    depends: &["base"],
    exact_only: false,
};

fn registry(fields: &'static [FieldDecl]) -> erp_fields::Result<Registry> {
    registry_on(fields, false)
}

/// The registry of a node with (`keyed`) or without field keys.
fn registry_on(fields: &'static [FieldDecl], keyed: bool) -> erp_fields::Result<Registry> {
    RegistryBuilder::new([&ADDON])
        .with_decls([&*Box::leak(Box::new(
            ModelDecl::new("crypt_test", "crypt_test.person").fields(fields),
        ))])
        .field_keys(keyed)
        .build()
}

#[test]
fn an_encrypted_if_keyed_field_is_encrypted_only_on_a_node_with_keys() {
    let fields: &'static [FieldDecl] =
        const { &[FieldDecl::float("wage").encrypted_if_keyed(true)] };
    // no keys: an ordinary column, and the registry needs no keys
    let clear = registry_on(fields, false).unwrap();
    let field = clear
        .model("crypt_test.person")
        .unwrap()
        .field("wage")
        .unwrap();
    assert!(field.encrypted_if_keyed && !field.encrypted && field.prefetch);
    assert_eq!(field.column(), Some(erp_fields::ColumnType::Float8));
    require_keys(&clear, None).unwrap();
    // keys: an encrypted field like any other
    let sealed = registry_on(fields, true).unwrap();
    let field = sealed
        .model("crypt_test.person")
        .unwrap()
        .field("wage")
        .unwrap();
    assert!(field.encrypted_if_keyed && field.encrypted && !field.prefetch);
    assert_eq!(field.column(), Some(erp_fields::ColumnType::Bytea));
    require_keys(&sealed, None).unwrap_err();

    // what an encrypted field cannot have is refused on both nodes
    for keyed in [false, true] {
        for (fields, expected) in [
            (
                const { &[FieldDecl::boolean("n").encrypted_if_keyed(true)] }
                    as &'static [FieldDecl],
                "can be encrypted",
            ),
            (
                const { &[FieldDecl::char("n").encrypted_if_keyed(true).tracking(10)] },
                "tracking an encrypted field is refused",
            ),
            (
                const {
                    &[FieldDecl::char("n")
                        .encrypted_if_keyed(true)
                        .blind_index(true)]
                },
                "blind_index is for an encrypted field",
            ),
        ] {
            let error = registry_on(fields, keyed).unwrap_err();
            assert!(error.message().contains(expected), "{}", error.message());
        }
    }
}

#[test]
fn a_registry_with_an_encrypted_field_needs_keys() {
    let with = registry(const { &[FieldDecl::char("national_id").encrypted(true)] }).unwrap();
    let error = require_keys(&with, None).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Programming);
    assert!(
        error
            .message()
            .contains("crypt_test.person.national_id is encrypted")
            && error.message().contains("field_key_file"),
        "{}",
        error.message()
    );
    require_keys(&with, Some(&keys(ONLY_K1))).unwrap();
    let without = registry(const { &[FieldDecl::char("name")] }).unwrap();
    require_keys(&without, None).unwrap();
}

#[test]
fn an_encrypted_field_has_a_bytea_column_and_text_in_the_cache() {
    let registry = registry(
        const {
            &[
                FieldDecl::char("name"),
                FieldDecl::text("note").encrypted(true),
            ]
        },
    )
    .unwrap();
    let model = registry.model("crypt_test.person").unwrap();
    let field = model.field("note").unwrap();
    assert!(field.encrypted);
    assert_eq!(field.column(), Some(erp_fields::ColumnType::Bytea));
    assert_eq!(field.storage(), erp_fields::Storage::Str);
    assert!(Sealed::of(model, field).is_some());
    assert!(Sealed::of(model, model.field("name").unwrap()).is_none());
}

#[test]
fn an_encrypted_number_or_date_keeps_its_cache_type_and_leaves_the_prefetch_group() {
    let registry = registry(
        const {
            &[
                FieldDecl::char("name"),
                FieldDecl::integer("grade").encrypted(true),
                FieldDecl::float("rate").encrypted(true),
                FieldDecl::float_digits("salary", erp_fields::Digits::Unrounded).encrypted(true),
                FieldDecl::date("joined").encrypted(true),
                FieldDecl::text("note").encrypted(true).prefetch(true),
            ]
        },
    )
    .unwrap();
    let model = registry.model("crypt_test.person").unwrap();
    for (name, storage) in [
        ("grade", Storage::Int),
        ("rate", Storage::Float),
        ("salary", Storage::Decimal),
        ("joined", Storage::Date),
    ] {
        let field = model.field(name).unwrap();
        assert_eq!(
            field.column(),
            Some(erp_fields::ColumnType::Bytea),
            "{name}"
        );
        assert_eq!(field.storage(), storage, "{name}");
        // fetched and opened only when it is read
        assert!(!field.prefetch, "{name}");
        assert!(!model.prefetch_fields.contains(&field.id), "{name}");
    }
    assert!(model.field("name").unwrap().prefetch);
    // a declaration can still ask for it
    assert!(model.field("note").unwrap().prefetch);
}

#[test]
fn declarations_an_encrypted_field_cannot_have_are_refused() {
    for (fields, expected) in [
        (
            const { &[FieldDecl::boolean("n").encrypted(true)] } as &'static [FieldDecl],
            "only char, text, integer, float, monetary and date fields can be encrypted",
        ),
        (
            const { &[FieldDecl::datetime("n").encrypted(true)] },
            "this field is datetime",
        ),
        (
            const { &[FieldDecl::integer("n").encrypted(true).blind_index(true)] },
            "blind_index is for an encrypted char or text field",
        ),
        (
            const {
                &[FieldDecl::char("n")
                    .encrypted(true)
                    .index(Some(erp_fields::IndexKind::Btree))]
            },
            "cannot be indexed",
        ),
        (
            const { &[FieldDecl::char("n").encrypted(true).translate(true)] },
            "a translated field cannot be encrypted",
        ),
        (
            const { &[FieldDecl::char("n").encrypted(true).tracking(10)] },
            "tracking an encrypted field is refused",
        ),
        (
            const {
                &[FieldDecl::char("n")
                    .encrypted(true)
                    .store(false)
                    .compute("_c")]
            },
            "must be stored",
        ),
    ] {
        let error = registry(fields).unwrap_err();
        assert!(error.message().contains(expected), "{}", error.message());
    }
}

#[test]
fn a_blind_index_is_deterministic_and_does_not_contain_the_value() {
    let keys = keys(TWO_KEYS);
    let clear = "3201012345670001";
    let a = keys
        .blind_index("hr.employee", "national_id", clear.as_bytes())
        .unwrap();
    let b = keys
        .blind_index("hr.employee", "national_id", clear.as_bytes())
        .unwrap();
    assert_eq!(a, b, "equal values have equal blind indexes");
    assert!(!a.contains(clear));
    // the last key of the file derives the index: k1
    assert_eq!(keys.index_id(), "k1");
    let (id, hex) = a.split_once(':').unwrap();
    assert_eq!(id, "k1");
    assert_eq!(hex.len(), 64);
    assert!(
        hex.bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert_ne!(
        a,
        keys.blind_index("hr.employee", "national_id", b"3201012345670002")
            .unwrap()
    );
}

#[test]
fn each_field_and_model_has_its_own_blind_index_key() {
    let keys = keys(TWO_KEYS);
    let value = b"same value";
    let base = keys.blind_index("m", "f", value).unwrap();
    assert_ne!(base, keys.blind_index("m", "g", value).unwrap());
    assert_ne!(base, keys.blind_index("n", "f", value).unwrap());
    // the length prefixes keep ("ab", "c") and ("a", "bc") apart
    assert_ne!(
        keys.blind_index("ab", "c", value).unwrap(),
        keys.blind_index("a", "bc", value).unwrap()
    );
}

#[test]
fn a_new_sealing_key_leaves_the_blind_indexes_unchanged() {
    // TWO_KEYS is ONLY_K1 after a rotation that put k2 first
    let before = keys(ONLY_K1).blind_index("m", "f", b"v").unwrap();
    let after = keys(TWO_KEYS).blind_index("m", "f", b"v").unwrap();
    assert_eq!(before, after);
    // another key under the same id gives another index
    assert_ne!(before, keys(OTHER_K1).blind_index("m", "f", b"v").unwrap());
}

#[test]
fn blind_index_needs_an_encrypted_field() {
    let error = registry(const { &[FieldDecl::char("n").blind_index(true)] }).unwrap_err();
    assert!(
        error
            .message()
            .contains("blind_index is for an encrypted field"),
        "{}",
        error.message()
    );
    let with = registry(
        const {
            &[FieldDecl::char("national_id")
                .encrypted(true)
                .blind_index(true)]
        },
    )
    .unwrap();
    let model = with.model("crypt_test.person").unwrap();
    let field = model.field("national_id").unwrap();
    assert_eq!(
        field.blind_index_column().as_deref(),
        Some("national_id__bidx")
    );
    assert_eq!(
        key_columns(model, &["name", "national_id"]),
        ["name", "national_id__bidx"]
    );
    assert!(Blind::of(model, field).is_some());
}

#[linkme::distributed_slice(erp_registry::VAULTS)]
static CRYPT_TEST_VAULT: erp_registry::VaultDecl = erp_registry::VaultDecl {
    name: "crypt_test.pay",
    suspended_rules: &[],
    member_group: "crypt_test.staff",
    steward_group: "crypt_test.lead",
};

#[test]
fn a_vault_declaration_preserves_optional_storage_until_founding() {
    let fields = const { &[FieldDecl::float("wage").vault("crypt_test.pay")] };
    for keyed in [false, true] {
        let registry = registry_on(fields, keyed).unwrap();
        let spec = registry.model("crypt_test.person").unwrap();
        let wage = spec.field("wage").unwrap();
        assert_eq!(wage.encrypted, keyed);
        assert_eq!(wage.vault, Some("crypt_test.pay"));
        assert!(!spec.prefetch_fields.contains(&wage.id));
        assert_eq!(
            registry.vault("crypt_test.pay").unwrap().steward_group,
            "crypt_test.lead"
        );
    }
    let fields = const { &[FieldDecl::float("wage").vault("crypt_test.typo")] };
    assert!(
        registry_on(fields, true)
            .unwrap_err()
            .message()
            .contains("undeclared vault")
    );
}

#[test]
fn related_aliases_keep_the_vault_through_each_hop() {
    let fields = const {
        &[
            FieldDecl::many2one("peer", "crypt_test.person"),
            FieldDecl::char("rate").vault("crypt_test.pay"),
            FieldDecl::char("copied_rate")
                .related("peer.rate")
                .store(true),
            FieldDecl::char("second_rate").related("peer.copied_rate"),
        ]
    };
    let registry = registry_on(fields, true).unwrap();
    let model = registry.model("crypt_test.person").unwrap();
    for name in ["rate", "copied_rate", "second_rate"] {
        let field = model.field(name).unwrap();
        assert_eq!(field.vault, Some("crypt_test.pay"));
        assert!(field.encrypted);
        assert!(!model.prefetch_fields.contains(&field.id));
    }
}
