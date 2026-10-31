//! Per-minute trace of the burner city under each disturbance: packs, and how many
//! machines are in each state.

use celltorio::scenes::burner_city;
use celltorio::{Act, Status, TPS};

fn main() {
    for name in ["baseline", "coal-cut", "lab-shut", "carrier-stop"] {
        let mut c = burner_city(0.0, 2.0, 200_000);
        let s = TPS as u64;
        match name {
            "coal-cut" => {
                for d in c.p.coal_drills.clone() {
                    c.w.events.push((120 * s, Act::Enable(d, false)));
                    c.w.events.push((360 * s, Act::Enable(d, true)));
                }
            }
            "lab-shut" => {
                c.w.events.push((120 * s, Act::Sink(c.p.lab, false)));
                c.w.events.push((300 * s, Act::Sink(c.p.lab, true)));
            }
            "carrier-stop" => {
                c.w.events.push((120 * s, Act::Carrier(c.p.carrier, false)));
                c.w.events.push((240 * s, Act::Carrier(c.p.carrier, true)));
            }
            _ => {}
        }
        println!("{name}");
        let last = *c.p.science.last().unwrap();
        for t in 1..=(540 * s) {
            c.w.step();
            if t.is_multiple_of(60 * s) {
                let n = |st| c.w.machines.iter().filter(|m| m.status == st).count();
                println!(
                    " {:>4}s packs {:>4} work {:>2} noinput {:>2} full {:>2} nofuel {:>2} off {:>2}  coal belt {:>3} last science {:?} poll {:.0}",
                    t / s,
                    c.w.sinks[c.p.lab].taken,
                    n(Status::Working),
                    n(Status::NoInput),
                    n(Status::OutputFull),
                    n(Status::NoFuel),
                    n(Status::Disabled),
                    c.w.belts[0].items.len(),
                    c.w.machines[last].status,
                    c.w.field.total()
                );
            }
        }
        c.w.balance().unwrap();
    }
}
