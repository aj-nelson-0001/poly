// Generated from Poly source code.
// Target language: Goose (https://github.com/aardappel/goose).

import std;
import os;

// One line of stdin as an integer, or 0 when the line is missing or is not a
// number. `read_line` strips the newline and returns false at end of input.
fn read_prime_count() -> i32 {
    write_stdout("How many primes? ");
    flush_stdout();
    var line: u8[>..] = [];
    if (!read_line(line)) {
        return 0;
    }
    let n, ok = parse_int(trim(line));
    if (!ok) {
        return 0;
    }
    return n as i32;
}

fn no_print() -> bool {
    var buf: u8[>..] = [];
    return env("NO_PRINT", buf);
}

// Prime output is appended to one byte array and written with a single
// `write_stdout`, rather than one `print` (and one `fwrite`) per prime.
// Digits are appended by hand, so no string is allocated per prime.
var g_out: u8[>..] = [];

fn out_begin(count: i32) {
    g_out = [];
}

recursive fn out_digits(v: u32) {
    if (v >= 10) {
        out_digits(v / 10);
    }
    g_out.push('0' + (v % 10) as u8);
}

fn out_int(v: i32) {
    if (v < 0) {
        g_out.push('-');
        out_digits((0 - v) as u32);
    } else {
        out_digits(v as u32);
    }
    g_out.push('\n');
}

fn out_flush() {
    write_stdout(g_out);
    flush_stdout();
    g_out = [];
}

fn upper_bound(count: i32) -> i32 {
    var bits: i32 = 1;
    var t: i32 = count;
    while (((t) > (1))) {
        t = ((t) / (2));
        bits = ((bits) + (1));
    }
    var limit: i32 = ((count) * (bits));
    if (((limit) < (16))) {
        limit = 16;
    }
    return limit;
}


fn sieve(limit: i32) -> bool[>..] {
    var slots: i32 = ((((limit) / (2))) + (1));
    var is_composite: bool[>..] = [];
    var i: i32 = 0;
    while (((i) < (slots))) {
        (is_composite).push(false);
        i = ((i) + (1));
    }
    var p: i32 = 3;
    while (((((p) * (p))) <= (limit))) {
        if ((!(is_composite)[((p) / (2))])) {
            var multiple: i32 = ((p) * (p));
            while (((multiple) <= (limit))) {
                (is_composite)[((multiple) / (2))] = true;
                multiple = ((multiple) + (((2) * (p))));
            }
        }
        p = ((p) + (2));
    }
    return is_composite;
}


fn main() {
    var count: i32 = read_prime_count();
    if (((count) <= (0))) {
        print("expected a positive number of primes");
        return;
    }
    var limit: i32 = upper_bound(count);
    var is_composite: bool[>..] = sieve(limit);
    if ((!no_print())) {
        print(str("First ", str(count), " primes:"));
        out_begin(count);
        out_int(2);
        var printed: i32 = 1;
        var k: i32 = 3;
        while (((printed) < (count))) {
            if ((!(is_composite)[((k) / (2))])) {
                out_int(k);
                printed = ((printed) + (1));
            }
            k = ((k) + (2));
        }
        out_flush();
    }
}

