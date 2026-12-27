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

function read_str(    out, c, esc) {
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
            else if (esc == "u") i += 4
            else out = out esc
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
