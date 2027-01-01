use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pulsar_config::{
    ConfigError, ConfigManager, ConfigValue, NamespaceSchema, SchemaEntry, Validator,
};

fn schema_v1() -> NamespaceSchema {
    NamespaceSchema::new("V1", "first schema")
        .setting(
            "kept",
            SchemaEntry::new("Kept", 1_i64).validator(Validator::int_range(0, 100)),
        )
        .setting(
            "limited",
            SchemaEntry::new("Limited", 2_i64).validator(Validator::int_range(0, 10)),
        )
        .setting("retyped", SchemaEntry::new("Retyped", 1_i64))
        .setting("removed", SchemaEntry::new("Removed", true))
        .setting(
            "untouched",
            SchemaEntry::new("Untouched", 80_i64).validator(Validator::int_range(0, 200)),
        )
        .setting(
            "locked",
            SchemaEntry::new("Locked", "old locked").read_only(),
        )
}

fn schema_v2() -> NamespaceSchema {
    NamespaceSchema::new("V2", "second schema")
        .setting(
            "kept",
            SchemaEntry::new("Kept", 50_i64).validator(Validator::int_range(0, 100)),
        )
        .setting(
            "limited",
            SchemaEntry::new("Limited", 3_i64).validator(Validator::int_range(0, 5)),
        )
        .setting("retyped", SchemaEntry::new("Retyped", "now text"))
        .setting("added", SchemaEntry::new("Added", "fresh"))
        .setting(
            "untouched",
            SchemaEntry::new("Untouched", 100_i64).validator(Validator::int_range(0, 200)),
        )
        .setting(
            "locked",
            SchemaEntry::new("Locked", "new locked").read_only(),
        )
}

#[test]
fn replace_keeps_a_value_the_new_schema_accepts() {
    let m = ConfigManager::new();
    let h = m.register("ns", "o", schema_v1()).unwrap();
    h.set("kept", 42_i64).unwrap();

    m.replace_schema("ns", "o", schema_v2()).unwrap();

    assert_eq!(h.get_int("kept").unwrap(), 42);
}

#[test]
fn replace_resets_untouched_and_read_only_values_to_the_new_defaults() {
    let m = ConfigManager::new();
    let h = m.register("ns", "o", schema_v1()).unwrap();
    assert_eq!(h.get_int("untouched").unwrap(), 80);
    assert_eq!(h.get_string("locked").unwrap(), "old locked");

    m.replace_schema("ns", "o", schema_v2()).unwrap();

    assert_eq!(h.get_int("untouched").unwrap(), 100);
    assert_eq!(h.get_string("locked").unwrap(), "new locked");
}

#[test]
fn replace_resets_values_refused_by_new_type_or_validators() {
    let m = ConfigManager::new();
    let h = m.register("ns", "o", schema_v1()).unwrap();
    h.set("limited", 9_i64).unwrap();
    h.set("retyped", 9_i64).unwrap();

    m.replace_schema("ns", "o", schema_v2()).unwrap();

    assert_eq!(h.get_int("limited").unwrap(), 3);
    assert_eq!(h.get_string("retyped").unwrap(), "now text");
}

#[test]
fn replace_adds_new_keys_and_removes_old_ones() {
    let m = ConfigManager::new();
    let h = m.register("ns", "o", schema_v1()).unwrap();

    m.replace_schema("ns", "o", schema_v2()).unwrap();

    assert_eq!(h.get_string("added").unwrap(), "fresh");
    assert!(matches!(
        h.get("removed"),
        Err(ConfigError::UnknownKey { .. })
    ));
    assert!(matches!(
        h.set("removed", false),
        Err(ConfigError::UnknownKey { .. })
    ));
    let keys: Vec<String> = h.list_settings().into_iter().map(|s| s.key).collect();
    assert!(!keys.iter().any(|k| k == "removed"));
    assert!(keys.iter().any(|k| k == "added"));
}

#[test]
fn old_handle_and_listener_keep_working_after_replace() {
    let m = ConfigManager::new();
    let h = m.register("ns", "o", schema_v1()).unwrap();
    h.set("kept", 42_i64).unwrap();
    h.set("limited", 9_i64).unwrap();

    let heard = Arc::new(Mutex::new(0_usize));
    let counter = Arc::clone(&heard);
    let read_back = h.clone();
    let _guard = h
        .on_change("limited", move |event| {
            assert_eq!(event.old_value, Some(ConfigValue::Int(9)));
            assert_eq!(event.new_value, ConfigValue::Int(3));
            assert_eq!(read_back.get_int("kept").unwrap(), 42);
            *counter.lock().unwrap() += 1;
        })
        .unwrap();

    m.replace_schema("ns", "o", schema_v2()).unwrap();
    assert_eq!(
        *heard.lock().unwrap(),
        1,
        "the old listener hears the replace"
    );

    assert_eq!(h.get_int("kept").unwrap(), 42);
    h.set("kept", 7_i64).unwrap();
    assert_eq!(h.get_int("kept").unwrap(), 7);
    assert_eq!(h.get_string("added").unwrap(), "fresh");
}

#[test]
fn replace_fires_change_events_for_each_changed_value() {
    let m = ConfigManager::new();
    let h = m.register("ns", "o", schema_v1()).unwrap();
    h.set("kept", 42_i64).unwrap();
    h.set("limited", 9_i64).unwrap();
    h.set("retyped", 9_i64).unwrap();

    let events: Arc<Mutex<Vec<(String, Option<ConfigValue>, ConfigValue)>>> =
        Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&events);
    let read_back = h.clone();
    let _guard = h.on_any_change(move |event| {
        let _ = read_back.get("kept");
        recorded.lock().unwrap().push((
            event.key.clone(),
            event.old_value.clone(),
            event.new_value.clone(),
        ));
    });

    m.replace_schema("ns", "o", schema_v2()).unwrap();

    let events = events.lock().unwrap();
    let keys: Vec<&str> = events.iter().map(|(key, _, _)| key.as_str()).collect();
    assert!(keys.contains(&"limited"));
    assert!(keys.contains(&"retyped"));
    assert!(keys.contains(&"added"));
    assert!(
        !keys.contains(&"kept"),
        "unchanged kept value fires nothing"
    );
    assert!(!keys.contains(&"removed"));

    let limited = events.iter().find(|(key, _, _)| key == "limited").unwrap();
    assert_eq!(limited.1, Some(ConfigValue::Int(9)));
    assert_eq!(limited.2, ConfigValue::Int(3));
    let added = events.iter().find(|(key, _, _)| key == "added").unwrap();
    assert_eq!(added.1, None);
    assert_eq!(added.2, ConfigValue::String("fresh".into()));
}

#[test]
fn replace_unregistered_owner_returns_not_found() {
    let m = ConfigManager::new();
    assert!(matches!(
        m.replace_schema("ns", "missing", schema_v1()),
        Err(ConfigError::OwnerNotFound { .. })
    ));
}

#[test]
fn concurrent_read_write_replace_and_reregister_do_not_panic() {
    let m = Arc::new(ConfigManager::new());
    let h = m.register("ns", "o", schema_v1()).unwrap();
    let _global = m.on_any_change(|_| {});
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut threads = Vec::new();

    for _ in 0..2 {
        let m = Arc::clone(&m);
        let h = h.clone();
        threads.push(std::thread::spawn(move || {
            while Instant::now() < deadline {
                let _ = m.get("ns", "o", "kept");
                let _ = h.get("kept");
                let _ = m.list_settings("ns", "o");
                let _ = m.search("kept");
            }
        }));
    }

    {
        let h = h.clone();
        threads.push(std::thread::spawn(move || {
            while Instant::now() < deadline {
                let _ = h.set("kept", 5_i64);
                let _ = h.reset_to_default("kept");
            }
        }));
    }

    {
        let m = Arc::clone(&m);
        let h = h.clone();
        threads.push(std::thread::spawn(move || {
            let mut flip = false;
            while Instant::now() < deadline {
                let schema = if flip { schema_v1() } else { schema_v2() };
                let _ = m.replace_schema("ns", "o", schema);
                let _ = h.get("kept");
                flip = !flip;
            }
        }));
    }

    {
        let m = Arc::clone(&m);
        threads.push(std::thread::spawn(move || {
            while Instant::now() < deadline {
                m.unregister("ns", "o");
                let _ = m.register("ns", "o", schema_v1());
            }
        }));
    }

    for thread in threads {
        thread.join().unwrap();
    }
}
