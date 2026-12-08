// Generated from Poly source code
#![allow(
    unused_variables,
    unused_mut,
    unused_imports,
    dead_code,
    unused_parens,
    unreachable_patterns
)]

fn upper_bound(count: i32) -> i32 {
    let mut bits: i32 = 1;
    let mut t: i32 = count;
    while (t > 1) {
        t = ((t).wrapping_div(2_i32));
        bits = (bits).wrapping_add(1_i32);
    }
    let mut limit: i32 = (count).wrapping_mul(bits);
    if (limit < 16) {
        limit = 16;
    }

    return limit;
}

fn sieve(limit: i32) -> Vec<bool> {
    let mut slots: i32 = (((limit).wrapping_div(2_i32)) + 1);
    let mut is_composite: Vec<bool> = vec![];
    let mut i: i32 = 0;
    while (i < slots) {
        is_composite.push(false);
        i = (i).wrapping_add(1_i32);
    }
    let mut p: i32 = 3;
    while ((p).wrapping_mul(p) <= limit) {
        if (!is_composite[((p).wrapping_div(2_i32)) as usize]) {
            let mut multiple: i32 = (p).wrapping_mul(p);
            while (multiple <= limit) {
                is_composite[((multiple).wrapping_div(2_i32)) as usize] = true;
                multiple = (multiple + (2_i32).wrapping_mul(p));
            }
        }

        p = (p).wrapping_add(2_i32);
    }
    return is_composite;
}

fn main() {
    println!("{}", String::from("How many primes? "));
    let mut count: i32 = {
        let input = {
            let mut __poly_input = String::new();
            std::io::stdin()
                .read_line(&mut __poly_input)
                .unwrap_or_else(|e| {
                    eprintln!("Poly runtime error: {e}");
                    std::process::exit(1)
                });
            __poly_input
        };
        input.trim().parse::<i32>().unwrap_or_default()
    };
    if (count <= 0) {
        eprintln!(
            "[WARN] {}",
            String::from("expected a positive number of primes")
        );
        return;
    }

    let mut limit: i32 = upper_bound(count);
    let mut is_composite: Vec<bool> = sieve(limit);
    if (!no_print()) {
        println!(
            "{}",
            format!(
                "{}{}{}",
                String::from("First "),
                format!("{:?}", count),
                String::from(" primes:")
            )
        );
        out_begin(count);
        let mut printed: i32 = 0;
        if (count > 0) {
            out_int(2);
            printed = 1;
        }

        let mut k: i32 = 3;
        while (printed < count) {
            if (!is_composite[((k).wrapping_div(2_i32)) as usize]) {
                out_int(k);
                printed = (printed).wrapping_add(1_i32);
            }

            k = (k).wrapping_add(2_i32);
        }
        out_flush()
    }
}

use std::cell::RefCell;
use std::io::Write;

thread_local! {
    static OUT: RefCell<Vec<u8>> = RefCell::new(Vec::new());
}

fn no_print() -> bool {
    std::env::var_os("NO_PRINT").is_some()
}

fn out_begin(count: i32) {
    OUT.with(|b| {
        let mut buf = b.borrow_mut();
        buf.clear();
        buf.reserve((count as usize) * 10 + 64);
    });
}

fn out_int(v: i32) {
    OUT.with(|b| {
        let mut buf = b.borrow_mut();
        let mut tmp = [0u8; 12];
        let mut i = tmp.len();
        let mut v = v;
        loop {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        buf.extend_from_slice(&tmp[i..]);
        buf.push(b'\n');
    });
}

fn out_flush() {
    OUT.with(|b| {
        let buf = b.borrow();
        let out = std::io::stdout();
        let mut lock = out.lock();
        lock.write_all(&buf[..]).unwrap();
        lock.flush().unwrap();
    });
}

