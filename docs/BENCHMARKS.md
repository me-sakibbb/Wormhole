# Benchmarks

## Against seven other download managers
Measured on 31 December 2026 on GitHub's computers, with Wormhole 0.5.0, IDM 6.43 (trial), Free Download Manager (FDM) 6.38, JDownloader 2, AB Download Manager 1.12.0, Gopeed 2.0.0, Motrix 2.7.2 and aria2 1.37.0. The others were measured once as they are after installing and once with the most connections their settings allow. Wormhole kept its normal settings both times. All programs were already open, as they are in daily use.

- **As installed:** Wormhole was fastest in 21 of 25 tests, level in 4 and behind in none.
- **Others at their maximum of 15 to 256 connections:** Wormhole was fastest in 20 of 25 tests, level in 2 and behind in 3.
- **Where it is behind:** with 100 MB files from sites that limit each connection, AB Download Manager with 256 connections was 0.1 to 0.2 s faster in 3 tests.
- **Files of 1 GB or more:** Wormhole was fastest in all 13 tests, with both settings.
- **A full line:** no program can go faster than the line, so differences there are small.

**Free memory matters.** Wormhole collects a file in memory if it fits in three quarters of what is free, and Windows writes it to the disk in the background. 10 GB needs about 13 GB free, and the test computers have 16 GB in all. In each of the four 10 GB tests without a full line, one run took 64 to 90 s instead of 7 to 17 s. That is the speed of the disk, so there was probably too little free memory at that moment. The median hides these runs; the single results show them. On a PC with less free memory, expect the speed of the disk for such files.

**What "finished" means.** The complete file can be opened, for every program. Windows may still be writing it to the disk, as with many programs. For Wormhole that took about 18 s with 3 GB and about a minute with 10 GB on these computers. If the power fails in that time, the file can be damaged.

**As installed**

<!-- running default, written by scripts/benchmark.py -->
| 100 MB file, unless noted | Wormhole | IDM | FDM | JDownloader | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.57 s** | 8.84 s | 2.87 s | 40.0 s | 5.00 s | 2.51 s | 2.69 s | 40.0 s | 166 MB/s |
| Same, 1 GB | **1.94 s** | 54.8 s | 27.0 s | 400.0 s | 50.0 s | 25.0 s | 26.9 s | 400.0 s | 129 MB/s |
| Same, 3 GB | **5.16 s** | 173.8 s | 81.0 s | not finished | 150.0 s | 75.2 s | 75.4 s | not finished | 120 MB/s |
| Same, 10 GB | **16.9 s** | 568.4 s | 268.7 s | not finished | 500.7 s | 250.6 s | 250.5 s | not finished | 151 MB/s |
| Limit of 1 MB/s per connection | **0.87 s** | 16.3 s | 6.98 s | 100.0 s | 12.5 s | 6.26 s | 6.36 s | 100.0 s | 97 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.50 s** | 7.88 s | 2.49 s | 30.1 s | 3.80 s | 2.64 s | 3.90 s | 30.7 s | 163 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.59 s** | 9.21 s | 4.19 s | 40.2 s | 5.28 s | 2.98 s | 2.94 s | 40.1 s | 168 MB/s |
| Same, 3 GB | **5.62 s** | 162.9 s | 81.9 s | not finished | 150.2 s | 75.5 s | 78.5 s | not finished | 164 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.59 s** | 9.09 s | 3.46 s | not finished | 7.04 s | 3.58 s | 2.69 s | not finished | 167 MB/s |
| Same, 3 GB | **5.22 s** | 157.1 s | 169.1 s | not finished | 245.7 s | 140.2 s | not finished | not finished | 167 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.78 s** | 10.3 s | 4.52 s | not finished | 11.0 s | 5.82 s | 25.2 s | 40.0 s † | 161 MB/s |
| Same, 3 GB | **6.52 s** | 213.5 s | 101.3 s | not finished | 200.4 s | 93.9 s | 113.2 s | not finished | 165 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.86 s** | 10.3 s | 7.99 s | 40.1 s | 8.69 s † | 15.0 s | 27.4 s † | 40.0 s | 169 MB/s |
| Same, 1 GB | **66.8 s** | 70.8 s | 72.7 s | 400.1 s | 67.9 s | 76.6 s | 88.1 s | 400.0 s | 167 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.01 s** | 11.1 s | 8.81 s | 8.12 s | 8.11 s | **8.06 s** | **8.05 s** | 8.62 s | 171 MB/s |
| Same, and the server is far away | **8.32 s** | 12.4 s | 8.81 s | 8.98 s | **8.29 s** | 9.15 s | 8.71 s | 8.98 s | 166 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.98 s** | 12.7 s | 8.34 s | 8.69 s | 10.2 s | 14.6 s | 18.2 s | 17.8 s | 166 MB/s |
| Same, 10 GB | **80.1 s** | 152.1 s | 83.7 s † | 87.2 s | 102.3 s | 179.7 s | 140.8 s | 147.7 s | 169 MB/s |
| Nothing limits the speed, 1 GB | **0.70 s** | 8.31 s | 13.2 s | 8.96 s | 6.71 s | 10.8 s | 12.1 s | 14.5 s | 157 MB/s |
| Same, 3 GB | **1.90 s** | 32.7 s | 33.7 s | 18.9 s | 22.3 s | 53.6 s | 34.9 s | 37.9 s | 167 MB/s |
| Same, 10 GB | **7.14 s** | 133.4 s | 108.2 s † | 60.4 s | 76.8 s | 168.9 s | 115.9 s | 129.2 s | 127 MB/s |
| Real site: kernel.org, 148 MB | **0.30 s** | 3.58 s † | 1.08 s | 2.18 s | 0.46 s | 1.52 s | 2.05 s | 2.35 s | 165 MB/s |
| Real site: Google, 87 MB | **0.51 s** | 3.56 s | 1.98 s | 1.50 s | **0.48 s** | 0.55 s | 1.40 s | 1.39 s | 165 MB/s |
| Real site: Mozilla, 73 MB | **0.22 s** | 3.33 s † | 1.05 s | 1.24 s | **0.26 s** | 0.66 s | 1.34 s | 1.22 s | 165 MB/s |
| Real site: Google, 1.2 GB | **2.16 s** | 10.6 s | 25.5 s | 9.73 s | 9.25 s | 5.94 s | 15.6 s | 20.6 s | 167 MB/s |
<!-- end -->

<details>
<summary><b>With the most connections each program allows</b></summary>

<!-- running highest, written by scripts/benchmark.py -->
| 100 MB file, unless noted | Wormhole | IDM | FDM | JDownloader | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | 0.48 s | 7.57 s | 2.83 s | 3.05 s | **0.40 s** | 0.81 s | 1.75 s | 2.78 s | 169 MB/s |
| Same, 1 GB | **2.07 s** | 21.4 s | 27.1 s | 21.3 s | 23.4 s | 20.8 s | 16.4 s | 27.2 s | 144 MB/s |
| Same, 3 GB | **5.10 s** | 57.9 s | 80.2 s | 61.2 s | 23.3 s | 40.2 s | 36.5 s | 78.2 s | 165 MB/s |
| Same, 10 GB | **16.6 s** | 185.7 s | 267.4 s | 201.1 s | 220.8 s | 161.8 s | 117.9 s | 252.8 s | 168 MB/s |
| Limit of 1 MB/s per connection | 0.95 s | 10.4 s | 7.07 s | 6.33 s | **0.78 s** | 0.97 s | 2.64 s | 6.47 s | 169 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.50 s** | 7.66 s | 2.27 s | 2.67 s | 4.38 s | 3.05 s | 4.03 s | 4.24 s | 159 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.58 s** | 8.35 s | 4.17 s | 3.41 s | 0.93 s | 1.22 s | 1.99 s | 3.31 s | 173 MB/s |
| Same, 3 GB | **5.67 s** | 57.7 s | 81.9 s | 61.6 s | 53.0 s | 40.1 s | 41.2 s | 78.6 s | 166 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | 0.59 s | 7.79 s | 3.73 s | 4.15 s | **0.43 s** | 1.48 s | 1.83 s | 2.85 s | 168 MB/s |
| Same, 3 GB | **5.19 s** | 52.0 s | 167.7 s | not finished | 33.8 s | 41.0 s | not finished | not finished | 168 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.72 s** | 9.38 s | 4.39 s | 21.0 s | 2.25 s | 3.11 s | 4.27 s | 4.70 s | 164 MB/s |
| Same, 3 GB | **6.48 s** | 67.9 s | 100.8 s | 600.9 s | 40.6 s | 48.0 s | 40.3 s | 94.5 s | 167 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.86 s** | 10.5 s | 7.99 s | 40.9 s | 41.2 s † | 15.0 s | 12.5 s | 7.77 s | 166 MB/s |
| Same, 1 GB | **66.8 s** | 71.1 s | 75.2 s | 401.1 s † | 106.2 s † | 126.7 s | 368.5 s | 75.2 s | 166 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.03 s** | 11.8 s | 9.03 s | 8.29 s | **8.00 s** | 8.12 s | 8.43 s | 8.07 s | 164 MB/s |
| Same, and the server is far away | **8.31 s** | 12.2 s | 8.66 s | 9.13 s | 8.92 s | 9.26 s | 8.82 s | 8.85 s | 166 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.99 s** | 13.1 s | 8.32 s | 9.35 s | 15.8 s | 41.1 s | 19.4 s | 21.0 s | 140 MB/s |
| Same, 10 GB | **80.0 s** | 141.2 s | 83.9 s | 84.7 s | 119.4 s | 158.7 s | 142.2 s | 165.1 s | 166 MB/s |
| Nothing limits the speed, 1 GB | **1.17 s** | 6.69 s | 8.40 s | 6.93 s | 17.6 s | 49.3 s | 12.6 s | 15.2 s | 170 MB/s |
| Same, 3 GB | **1.68 s** | 37.2 s | 24.4 s | 18.4 s | 24.4 s | 38.0 s | 35.7 s | 37.9 s | 166 MB/s |
| Same, 10 GB | **6.61 s** | 134.4 s | 100.6 s | 59.5 s | 117.6 s † | 157.9 s | 118.1 s | 133.0 s | 168 MB/s |
| Real site: kernel.org, 148 MB | **0.44 s** | 3.86 s † | 1.25 s | 5.28 s | 4.62 s | 1.63 s | 3.55 s | 2.40 s | 163 MB/s |
| Real site: Google, 87 MB | **0.82 s** | 3.72 s | 1.97 s | 3.15 s | 2.68 s | **0.78 s** | 2.26 s | 1.60 s | 163 MB/s |
| Real site: Mozilla, 73 MB | **0.40 s** | 3.46 s † | 1.13 s | 2.85 s | 0.97 s | 0.92 s | 3.25 s | 1.19 s | 163 MB/s |
| Real site: Google, 1.2 GB | **2.08 s** | 10.1 s | 45.0 s | 21.6 s | 56.1 s | 5.73 s | 17.4 s | 20.7 s | 167 MB/s |
<!-- end -->

IDM 32, FDM 15, JDownloader 20, AB Download Manager 256, Gopeed 256, Motrix 64, aria2 16. As installed, they use 8, 15, 1, 8, 16, 16 and 1. Wormhole tunes itself: normally up to 128, and up to 256 for long downloads from sites that limit each connection.

</details>

<details>
<summary><b>When starting the program counts too</b></summary>

These are older results from 29 December 2026, with Wormhole 0.4.0 and without IDM, FDM and JDownloader. AB Download Manager has no command line, so it was already open and has an advantage here. Wormhole was fastest in 20 of 25 tests, level in 2 and behind in 3 with the others as installed, and fastest in 20 of 25 tests, level in 1 and behind in 4 with the others at their maximum.

**As installed**

<!-- started default, written by scripts/benchmark.py -->
| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.49 s** | 4.98 s | 2.65 s | 2.73 s | 40.0 s | 168 MB/s |
| Same, 1 GB | **3.42 s** | 50.0 s | 25.2 s | 28.7 s | 400.0 s | 160 MB/s |
| Same, 3 GB | **19.9 s** | 150.0 s | 76.2 s | 75.4 s | not finished | 146 MB/s |
| Same, 10 GB | **59.0 s** | 500.0 s | 250.2 s | 250.4 s | not finished | 167 MB/s |
| Limit of 1 MB/s per connection | **1.09 s** | 12.5 s † | 6.50 s | 6.47 s | 100.0 s | 119 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.45 s** | 3.79 s | 2.91 s | 3.96 s | 30.0 s | 168 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.56 s** | 5.19 s | 3.11 s | 2.90 s | 40.1 s | 165 MB/s |
| Same, 3 GB | **11.2 s** | 150.2 s | 75.6 s | 75.4 s | not finished | 166 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.58 s** | 7.02 s | 3.71 s | 2.88 s | not finished | 151 MB/s |
| Same, 3 GB | **17.8 s** | 246.7 s | 139.4 s | not finished | not finished | 125 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.69 s** | 11.0 s | 6.33 s | 25.2 s | 40.0 s † | 120 MB/s |
| Same, 3 GB | **11.8 s** | 200.4 s | 94.1 s | 107.7 s | not finished | 118 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.82 s** | 7.55 s | 15.1 s | 27.6 s † | 40.1 s | 170 MB/s |
| Same, 1 GB | **66.7 s** | 68.0 s | 76.7 s | 87.7 s | 400.0 s | 166 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.03 s** | **7.99 s** | 8.27 s | 8.12 s | 8.53 s | 170 MB/s |
| Same, and the server is far away | 8.46 s | **8.15 s** | 9.36 s | 8.79 s | 8.99 s | 168 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.99 s** | 10.7 s | 15.3 s | 18.4 s | 16.8 s | 160 MB/s |
| Same, 10 GB | **80.1 s** | 98.5 s | 176.7 s | 138.6 s | 144.4 s | 169 MB/s |
| Nothing limits the speed, 1 GB | **0.66 s** | 7.67 s | 12.9 s | 13.2 s | 14.9 s | 162 MB/s |
| Same, 3 GB | **17.6 s** | 17.7 s | 37.9 s | 33.4 s | 37.1 s | 166 MB/s |
| Same, 10 GB | **63.0 s** | 65.0 s | 148.2 s | 113.8 s | 127.5 s | 163 MB/s |
| Real site: kernel.org, 148 MB | **0.41 s** | **0.41 s** | 1.60 s | 1.97 s | 2.26 s | 167 MB/s |
| Real site: Google, 87 MB | 1.19 s | **0.63 s** | 1.16 s | 1.83 s | 1.99 s | 167 MB/s |
| Real site: Mozilla, 73 MB | 0.44 s | **0.23 s** | 0.81 s | 1.12 s | 1.10 s | 167 MB/s |
| Real site: Google, 1.2 GB | **3.95 s** | 10.7 s | 6.09 s | 16.1 s | 19.7 s | 164 MB/s |
<!-- end -->

**With the most connections each program allows**

<!-- started highest, written by scripts/benchmark.py -->
| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | 0.49 s | **0.29 s** | 1.89 s | 2.03 s | 3.14 s | 118 MB/s |
| Same, 1 GB | **3.88 s** | 11.2 s | 17.7 s | 17.5 s | 28.6 s | 120 MB/s |
| Same, 3 GB | **10.5 s** | 27.5 s | 42.0 s | 43.4 s | 77.8 s | 167 MB/s |
| Same, 10 GB | **59.6 s** | 174.3 s | 167.0 s | 121.9 s | 251.8 s | 162 MB/s |
| Limit of 1 MB/s per connection | 1.06 s | **0.67 s** | 1.45 s | 2.73 s | 6.53 s | 154 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.46 s** | 3.83 s | 4.63 s | 3.69 s | 3.79 s | 166 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | 0.56 s | **0.50 s †** | 1.23 s | 2.04 s | 3.06 s | 167 MB/s |
| Same, 3 GB | **12.0 s** | 39.6 s | 39.3 s | 39.9 s | 78.1 s | 168 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.54 s** | 2.15 s | 1.20 s | 1.78 s | 2.85 s | 169 MB/s |
| Same, 3 GB | **10.6 s** | 48.9 s | 43.6 s | not finished | not finished | 151 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.78 s** | 2.16 s | 3.30 s | 4.41 s | 6.73 s | 83 MB/s |
| Same, 3 GB | **12.0 s** | 33.2 s | 47.0 s | 44.6 s | 94.9 s | 171 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.86 s** | 40.7 s † | 15.1 s | 12.5 s | 23.1 s † | 163 MB/s |
| Same, 1 GB | **66.9 s** | 106.9 s † | 110.6 s | 368.6 s | 84.4 s | 161 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.03 s** | **7.98 s** | 8.66 s | 8.53 s | 8.11 s | 151 MB/s |
| Same, and the server is far away | 8.46 s | **8.28 s** | 9.45 s | 8.86 s | 8.94 s | 165 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **8.02 s** | 21.4 s | 11.8 s | 18.0 s | 15.2 s | 136 MB/s |
| Same, 10 GB | **80.1 s** | 102.0 s | 183.0 s | 143.8 s | 166.4 s | 163 MB/s |
| Nothing limits the speed, 1 GB | **0.63 s** | 17.4 s | 12.6 s | 13.1 s | 13.6 s | 81 MB/s |
| Same, 3 GB | **1.82 s** | 28.8 s † | 40.0 s | 37.2 s | 38.4 s | 164 MB/s |
| Same, 10 GB | **58.3 s** | 160.4 s | 153.6 s | 116.5 s | 135.9 s | 165 MB/s |
| Real site: kernel.org, 148 MB | **0.32 s** | 2.99 s † | 2.46 s | 2.75 s | 2.38 s | 168 MB/s |
| Real site: Google, 87 MB | **0.68 s** | 3.60 s | 0.90 s | 2.27 s | 1.47 s | 168 MB/s |
| Real site: Mozilla, 73 MB | **0.44 s** | 0.65 s | 1.18 s | 2.41 s | 1.22 s | 168 MB/s |
| Real site: Google, 1.2 GB | **2.34 s** | 24.9 s | 4.11 s | 16.0 s | 19.8 s | 165 MB/s |
<!-- end -->

</details>

Median of 5 runs, of 15 for the smaller files from real sites, and of 3 for 10 GB as installed. The fastest is bold, and so is anything within 0.05 s of it. "Not finished" means that the program gave up or needed longer than 4 to 15 minutes, depending on the size; after two such failures it was not tried again in that test. † Some runs did not finish, and the median leaves them out. "Disk" is how fast that computer's disk could write.

### How it was measured
- The programs took turns, and the contents of every finished file were checked.
- Except for the real sites, the server ran on the same computer and imitated the limits, so that all programs met the same conditions.
- After each download there was a pause, so that Windows could finish writing the previous file.
- The time starts when a program is told to begin. JDownloader inspects a link first, and that is not counted.
- Motrix was measured through the aria2 it contains, with the options of its profiles.
- JDownloader uses one connection after installing, which explains its times there. It also waits between connections once a site has refused some.

[All single results](benchmarks-ci.json), and the [workflow](../.github/workflows/benchmark.yml) that anybody can run again in a copy of this repository: `python scripts/benchmark.py run`. An [earlier comparison](benchmarks.json) with IDM, FDM, JDownloader and aria2 used Wormhole 0.1 and 0.2 on another PC.

## Why Wormhole is faster
- **More connections when they help.** It adds connections while the speed keeps rising, up to 256. IDM, FDM, JDownloader and aria2 stop at 15 to 32.
- **The disk does not hold it up.** Windows slows down programs that write faster than the disk. Wormhole fills the file through memory instead, if there is enough of it.
- **Slow connections do not hold it up.** It replaces them, and gives their remaining work to faster ones.
- **It starts quickly.** It begins with 16 connections and finds the best number within a fraction of a second.

When your own internet connection is the limit, no download manager can go faster than it.
