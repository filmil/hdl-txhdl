# SPDX-License-Identifier: Apache-2.0
#
# Renders docs/lean_units.tsv, the Lean gate's verdict on every unit of
# the single-process examples, as the rows of the two tables of
# //docs:lean (issue 2105). With -v mode=admitted, one row per admitted
# unit: example, unit, replay. With -v mode=refused, one row per group of
# refusals: the group, its count, and the examples it holds, each with
# its count of units where it has more than one.
function tex(s) {
    gsub(/\\/, "\\textbackslash{}", s)
    gsub(/_/, "\\_", s)
    gsub(/#/, "\\#", s)
    gsub(/&/, "\\\\&", s)
    return s
}
BEGIN { FS = "\t" }
/^#/ || NF < 4 { next }
mode == "admitted" && $3 == "admitted" {
    printf "\\code{%s} & %s & %s \\\\\n", tex($1), tex($2), tex($4)
}
mode == "refused" && $3 != "admitted" {
    if (!($3 in count)) order[++groups] = $3
    count[$3]++
    key = $3 SUBSEP $1
    if (!(key in per)) exs[$3] = exs[$3] SUBSEP $1
    per[key]++
}
END {
    if (mode != "refused") exit
    # The largest group first; equal groups in the order they appear.
    for (i = 1; i <= groups; i++)
        for (j = i + 1; j <= groups; j++)
            if (count[order[j]] > count[order[i]]) {
                t = order[i]; order[i] = order[j]; order[j] = t
            }
    for (i = 1; i <= groups; i++) {
        g = order[i]
        n = split(substr(exs[g], 2), list, SUBSEP)
        names = ""
        for (k = 1; k <= n; k++) {
            e = "\\code{" tex(list[k]) "}"
            if (per[g, list[k]] > 1) e = e "~(" per[g, list[k]] ")"
            names = names (k > 1 ? ", " : "") e
        }
        printf "%s & %d & %s \\\\\n", tex(g), count[g], names
    }
}
