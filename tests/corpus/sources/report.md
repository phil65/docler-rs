---
title: Quarterly Field Report
author: Corpus Author
---

# Summary

The field team visited **twelve sites** in the third quarter. Two sites were
*closed for maintenance*; the rest reported normal operation.[^1] Full data is
available at [the project page](https://example.org/field-report).

## Findings

1. Water levels
   - North basin: stable
   - South basin: rising
2. Equipment
   - Pump 3 replaced
   - Sensor array recalibrated
3. Staffing unchanged

| Site   | Visits | Status      | Cost (EUR) |
|--------|-------:|-------------|-----------:|
| Alpha  |      3 | normal      |   1,250.00 |
| Beta   |      2 | maintenance |     980.50 |
| Gamma  |      4 | normal      |   2,105.75 |
| Total  |      9 |             |   4,336.25 |

: Site visits in Q3

![Monthly visits per site](figure.png)

## Configuration

The sensors read their settings from a small file:

```toml
[sensor]
interval = 30
unit = "cm"
```

> Measurements below 5 cm are treated as noise and dropped.

# Outlook

Next quarter focuses on the south basin. Special characters: Größe, naïve,
café, 15 °C, ≤ 3 m, € 20, “quoted”, em — dash.

[^1]: Maintenance finished on 30 September.
