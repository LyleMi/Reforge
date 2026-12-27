BEGIN {
    hex_digits = "0123456789abcdef"
    for (idx = 1; idx <= 16; idx++) {
        ch = substr(hex_digits, idx, 1)
        hex_val[ch] = idx - 1
        hex_val[toupper(ch)] = idx - 1
    }
    awk_unicode = (sprintf("%c", 321) != "A")
}

function parse_hex4(str, pos,    k, ch, val) {
    if (pos + 3 > length(str)) return -1
    val = 0
    for (k = 0; k < 4; k++) {
        ch = substr(str, pos + k, 1)
        if (!(ch in hex_val)) return -1
        val = val * 16 + hex_val[ch]
    }
    return val
}

function encode_codepoint(cp,    b1, b2, b3, b4) {
    if (cp == 0) return "\\u0000"
    if (cp < 128) return sprintf("%c", cp)
    if (awk_unicode) return sprintf("%c", cp)
    if (cp < 2048) {
        b1 = 192 + int(cp / 64)
        b2 = 128 + (cp % 64)
        return sprintf("%c%c", b1, b2)
    }
    if (cp < 65536) {
        b1 = 224 + int(cp / 4096)
        b2 = 128 + (int(cp / 64) % 64)
        b3 = 128 + (cp % 64)
        return sprintf("%c%c%c", b1, b2, b3)
    }
    b1 = 240 + int(cp / 262144)
    b2 = 128 + (int(cp / 4096) % 64)
    b3 = 128 + (int(cp / 64) % 64)
    b4 = 128 + (cp % 64)
    return sprintf("%c%c%c%c", b1, b2, b3, b4)
}

function skip_ws(    c) {
    while (i <= n) {
        c = substr(buf, i, 1)
        if (c == " " || c == "\t" || c == "\r" || c == "\n") {
            i++
        } else {
            break
        }
    }
}

function read_str(    out, c, esc, cp, lo, full, raw_hex) {
    out = ""
    i++
    while (i <= n) {
        c = substr(buf, i, 1)
        if (c == "\"") {
            i++
            return out
        }
        if (c == "\\") {
            i++
            if (i > n) return out
            esc = substr(buf, i, 1)
            if (esc == "\"" || esc == "\\" || esc == "/") out = out esc
            else if (esc == "n") out = out "\n"
            else if (esc == "r") out = out "\r"
            else if (esc == "t") out = out "\t"
            else if (esc == "b") out = out "\b"
            else if (esc == "f") out = out "\f"
            else if (esc == "u") {
                cp = parse_hex4(buf, i + 1)
                if (cp < 0) {
                    out = out "\\u"
                } else {
                    raw_hex = substr(buf, i + 1, 4)
                    i += 4
                    if (cp >= 55296 && cp <= 56319) {
                        if (i + 6 <= n && substr(buf, i + 1, 2) == "\\u") {
                            lo = parse_hex4(buf, i + 3)
                            if (lo >= 56320 && lo <= 57343) {
                                full = 65536 + (cp - 55296) * 1024 + (lo - 56320)
                                out = out encode_codepoint(full)
                                i += 6
                            } else {
                                out = out "\\u" raw_hex
                            }
                        } else {
                            out = out "\\u" raw_hex
                        }
                    } else if (cp >= 56320 && cp <= 57343) {
                        out = out "\\u" raw_hex
                    } else {
                        out = out encode_codepoint(cp)
                    }
                }
            } else {
                out = out esc
            }
            i++
            continue
        }
        out = out c
        i++
    }
    return out
}

function skip_val(    c, depth, in_str, ch) {
    skip_ws()
    if (i > n) return
    c = substr(buf, i, 1)
    if (c == "\"") {
        read_str()
        return
    }
    if (c == "{" || c == "[") {
        depth = 0
        in_str = 0
        while (i <= n) {
            ch = substr(buf, i, 1)
            if (in_str) {
                if (ch == "\\") { i += 2; continue }
                if (ch == "\"") in_str = 0
            } else {
                if (ch == "\"") in_str = 1
                else if (ch == "{" || ch == "[") depth++
                else if (ch == "}" || ch == "]") {
                    depth--
                    if (depth == 0) { i++; return }
                }
            }
            i++
        }
        return
    }
    while (i <= n) {
        ch = substr(buf, i, 1)
        if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
        i++
    }
}

{ buf = buf $0 "\n" }

END {
    sub(/^\357\273\277/, "", buf)
    n = length(buf)
    i = 1
    skip_ws()
    if (substr(buf, i, 1) != "{") exit 0
    i++
    while (i <= n) {
        skip_ws()
        c = substr(buf, i, 1)
        if (c == "}") break
        if (c == ",") { i++; continue }
        if (c != "\"") break
        k = read_str()
        skip_ws()
        if (substr(buf, i, 1) != ":") break
        i++
        skip_ws()
        if (k == target) {
            if (substr(buf, i, 1) == "\"") {
                print read_str()
            } else {
                tok = ""
                while (i <= n) {
                    ch = substr(buf, i, 1)
                    if (ch == "," || ch == "}" || ch == "]" || ch == " " || ch == "\t" || ch == "\r" || ch == "\n") break
                    tok = tok ch
                    i++
                }
                print tok
            }
            exit 0
        }
        skip_val()
    }
}
