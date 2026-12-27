BEGIN {
    first = 1
    for (c = 0; c < 32; c++) {
        key = sprintf("%c", c)
        if (length(key) == 1) {
            ctrl[key] = sprintf("\\u%04x", c)
        }
    }
    ctrl["\b"] = "\\b"
    ctrl["\f"] = "\\f"
    ctrl["\n"] = "\\n"
    ctrl["\r"] = "\\r"
    ctrl["\t"] = "\\t"
}
{
    if (!first) printf "%s", "\\n"
    first = 0
    len = length($0)
    for (idx = 1; idx <= len; idx++) {
        ch = substr($0, idx, 1)
        if (ch == "\\") printf "%s", "\\\\"
        else if (ch == "\"") printf "%s", "\\\""
        else if (ch in ctrl) printf "%s", ctrl[ch]
        else printf "%s", ch
    }
}
