//! What the server encodes every tick and per script event.
//! `cargo bench -p am-protocol`.

use am_protocol::{PlayerState, ServerDatagram, Value, decode, encode, value};
use criterion::{Criterion, black_box, criterion_group, criterion_main};

/// What a player hears about each tick in a crowded spot: 32 others.
fn states() -> ServerDatagram {
    let players = (0..32u32)
        .map(|i| {
            let f = i as f32;
            (
                i,
                PlayerState {
                    seq: 1000 + i,
                    time_ms: 3_600_000 + i,
                    pos: [-1820.0 + f, -2004.0 - f, 4.9],
                    vel: [1.5, -0.5, 0.0],
                    heading: f * 0.1,
                    ..Default::default()
                },
            )
        })
        .collect();
    ServerDatagram::States {
        tick: 12345,
        players,
    }
}

/// A typical script event's arguments: a player, a name and a table.
fn event_args() -> Vec<Value> {
    vec![
        Value::Int(7),
        Value::Str("Lucia".into()),
        Value::Map(vec![
            (Value::Str("x".into()), Value::Float(-1820.5)),
            (Value::Str("y".into()), Value::Float(-2004.5)),
            (Value::Str("z".into()), Value::Float(4.9)),
            (
                Value::Str("items".into()),
                Value::List((0..10).map(Value::Int).collect()),
            ),
        ]),
    ]
}

fn codec(c: &mut Criterion) {
    let s = states();
    let bytes = encode(&s);
    c.bench_function("states_32_encode", |b| b.iter(|| encode(black_box(&s))));
    c.bench_function("states_32_decode", |b| {
        b.iter(|| decode::<ServerDatagram>(black_box(&bytes)).unwrap())
    });
    let args = event_args();
    let packed = value::encode_list(&args);
    c.bench_function("event_args_encode", |b| {
        b.iter(|| value::encode_list(black_box(&args)))
    });
    c.bench_function("event_args_decode", |b| {
        b.iter(|| value::decode_list(black_box(&packed)).unwrap())
    });
}

criterion_group!(benches, codec);
criterion_main!(benches);
