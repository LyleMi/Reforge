BEGIN { first = 1 }
{
    if (!first) printf "%s", "\\n"
    first = 0
    len = length($0)
    for (idx = 1; idx <= len; idx++) {
        ch = substr($0, idx, 1)
        if (ch == "\\") printf "%s", "\\\\"
        else if (ch == "\"") printf "%s", "\\\""
        else if (ch == "\t") printf "%s", "\\t"
        else if (ch == "\r") { }
        else printf "%s", ch
    }
}
