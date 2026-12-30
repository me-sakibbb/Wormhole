# Benchmarks

## Against other open-source programs
Measured with Wormhole 0.4.0. AB Download Manager, Gopeed, Motrix and aria2 were measured on GitHub's computers on 29 December 2026, once as they are after installing and once with the most connections their settings allow. Wormhole kept its normal settings both times. All programs were already open, as they are in daily use.

- **As installed:** Wormhole was fastest in 22 of 25 tests, level in 2 and behind in 1.
- **Others at their maximum of 64 to 256 connections:** Wormhole was fastest in 21 of 25 tests, level in 3 and behind in 1.
- **Where it is behind:** on a full line with a distant server, AB Download Manager is up to 0.3 s faster. With 100 MB files from sites that limit each connection, its 256 connections can finish sooner than Wormhole's 128. With 256, Wormhole was faster in 2 of 11 tests, slower in 3 and about equal in the rest, so it stays at 128.
- **A full line:** no program can go faster than the line, so differences there are small.
- **3 GB files vary:** they took Wormhole between 2 and 23 s without a limit, depending on when Windows begins writing to the disk.

**As installed**

<!-- running default, written by scripts/benchmark.py -->
| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.50 s** | 5.00 s | 2.52 s | 2.73 s | 40.0 s | 161 MB/s |
| Same, 1 GB | **3.41 s** | 50.0 s | 25.0 s | 28.4 s | 400.0 s | 148 MB/s |
| Same, 3 GB | **24.6 s** | 150.0 s | 75.0 s | 75.4 s | not finished | 130 MB/s |
| Same, 10 GB | **58.6 s** | 500.0 s | 250.0 s | 250.5 s | not finished | 166 MB/s |
| Limit of 1 MB/s per connection | **1.04 s** | 12.5 s | 6.26 s | 6.36 s | 100.0 s | 166 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.42 s** | 3.79 s | 2.80 s | 3.57 s | 30.0 s | 167 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.57 s** | 5.22 s | 2.98 s | 2.93 s | 40.1 s | 168 MB/s |
| Same, 3 GB | **11.1 s** | 150.2 s | 75.5 s | 75.6 s | not finished | 49 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.52 s** | 7.00 s † | 3.52 s | 2.77 s | not finished | 170 MB/s |
| Same, 3 GB | **18.9 s** | 239.4 s | 139.0 s | not finished | not finished | 164 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.79 s** | 11.0 s | 5.97 s | 25.2 s | 40.0 s † | 166 MB/s |
| Same, 3 GB | **23.6 s** | 200.3 s | 94.9 s | 107.6 s | not finished | 119 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.84 s** | 7.54 s | 10.4 s | 27.6 s | 40.0 s | 163 MB/s |
| Same, 1 GB | **66.7 s** | 67.9 s | 90.8 s | 75.1 s | 400.0 s | 164 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.02 s** | **7.99 s** | 8.04 s | 8.08 s | 8.52 s | 137 MB/s |
| Same, and the server is far away | 8.43 s | **8.30 s** | 9.34 s | 9.02 s | 9.15 s | 124 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.97 s** | 10.3 s | 13.9 s | 18.3 s | 14.6 s | 164 MB/s |
| Same, 10 GB | **80.2 s** | 101.0 s | 193.1 s | 140.1 s | 161.1 s | 94 MB/s |
| Nothing limits the speed, 1 GB | **0.48 s** | 8.08 s | 14.3 s | 12.6 s | 14.1 s | 156 MB/s |
| Same, 3 GB | **18.9 s** | 23.6 s | 58.9 s | 39.9 s | 45.5 s | 167 MB/s |
| Same, 10 GB | **62.7 s** | 80.5 s † | 164.4 s | 114.3 s | 118.0 s | 167 MB/s |
| Real site: kernel.org, 148 MB | **0.24 s** | 0.61 s | 1.84 s | 1.85 s | 2.33 s | 162 MB/s |
| Real site: Google, 87 MB | **0.41 s** | 0.69 s | **0.45 s** | 1.23 s | 1.34 s | 162 MB/s |
| Real site: Mozilla, 73 MB | **0.20 s** | 0.35 s | 0.64 s | 0.84 s | 1.06 s | 162 MB/s |
| Real site: Google, 1.2 GB | **2.79 s** | 10.4 s | 6.10 s | 15.9 s | 18.9 s | 165 MB/s |
<!-- end -->

<details>
<summary><b>With the most connections each program allows</b></summary>

<!-- running highest, written by scripts/benchmark.py -->
| 100 MB file, unless noted | Wormhole | AB Download Manager | Gopeed | Motrix | aria2 | Disk |
|---|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **0.49 s** | **0.46 s** | 0.99 s | 1.88 s | 2.81 s | 164 MB/s |
| Same, 1 GB | **3.54 s** | 14.0 s | 21.9 s | 11.8 s | 27.7 s | 157 MB/s |
| Same, 3 GB | **20.9 s** | 42.6 s | 63.9 s | 42.5 s | 79.3 s | 150 MB/s |
| Same, 10 GB | **61.2 s** | 104.7 s | 180.4 s | 119.0 s | 253.6 s | 155 MB/s |
| Limit of 1 MB/s per connection | 1.04 s | **0.72 s †** | 0.90 s | 2.62 s | 6.48 s | 168 MB/s |
| Limit of 10 MB/s per connection, 300 MB | **0.43 s** | 5.23 s | 3.54 s | 3.65 s | 3.73 s | 166 MB/s |
| Limit of 2.5 MB/s, and 100 ms delay | **0.55 s** | 0.98 s | 1.17 s | 2.02 s | 3.04 s | 152 MB/s |
| Same, 3 GB | **18.2 s** | 54.2 s | 40.4 s | 36.1 s | 75.8 s | 168 MB/s |
| Limit of 2.5 MB/s, and connections keep breaking | **0.49 s** | 0.72 s | 0.88 s | 1.86 s | 2.83 s | 137 MB/s |
| Same, 3 GB | **11.4 s** | 41.2 s | 41.7 s | not finished | not finished | 132 MB/s |
| Limit of 2.5 MB/s, and 1 in 5 connections is very slow | **0.93 s** | 2.14 s | 3.13 s | 4.28 s | 4.48 s | 159 MB/s |
| Same, 3 GB | **12.0 s** | 30.7 s | 43.4 s | 40.0 s | 94.7 s | 152 MB/s |
| Limit of 2.5 MB/s, and at most 6 connections | **6.81 s** | 40.5 s † | 15.0 s | 12.9 s | 8.11 s | 158 MB/s |
| Same, 1 GB | **66.7 s** | 112.4 s † | 115.5 s | 368.6 s | 75.3 s | 159 MB/s |
| Your own connection is the limit (100 Mbit/s) | **8.01 s** | 8.38 s | **8.02 s** | 8.56 s | **8.05 s** | 84 MB/s |
| Same, and the server is far away | **8.45 s** | **8.47 s** | 9.38 s | 8.89 s | 9.23 s | 138 MB/s |
| Your own connection is the limit (1 Gbit/s), 1 GB | **7.99 s** | 11.9 s | 11.9 s | 17.3 s | 16.0 s | 165 MB/s |
| Same, 10 GB | **80.3 s** | 150.5 s | 159.1 s | 142.8 s | 168.1 s | 163 MB/s |
| Nothing limits the speed, 1 GB | **0.76 s** | 16.2 s | 10.3 s | 13.4 s | 13.7 s | 162 MB/s |
| Same, 3 GB | **1.67 s** | 29.1 s | 42.0 s | 36.4 s | 41.8 s | 166 MB/s |
| Same, 10 GB | **60.6 s** | 103.7 s | 149.4 s | 116.5 s | 124.9 s | 167 MB/s |
| Real site: kernel.org, 148 MB | **0.62 s** | 3.64 s | 1.90 s | 2.81 s | 2.48 s | 166 MB/s |
| Real site: Google, 87 MB | **0.78 s** | 6.02 s | 0.91 s | 2.57 s | 1.63 s | 166 MB/s |
| Real site: Mozilla, 73 MB | **0.55 s** | 1.06 s | 1.07 s | 1.09 s | 1.14 s | 166 MB/s |
| Real site: Google, 1.2 GB | **5.07 s** | 55.3 s | 8.55 s | 17.5 s | 21.4 s | 165 MB/s |
<!-- end -->

AB Download Manager 256, Gopeed 256, Motrix 64, aria2 16. Wormhole 128, its normal setting.

</details>

<details>
<summary><b>When starting the program counts too</b></summary>

This is how earlier results were measured. AB Download Manager has no command line, so it was already open and has an advantage here. Wormhole was fastest in 20 of 25 tests, level in 2 and behind in 3 with the others as installed, and fastest in 20 of 25 tests, level in 1 and behind in 4 with the others at their maximum.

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

Median of 5 runs, or 15 for the smaller files from real sites. The fastest is bold, and so is anything within 0.05 s of it. "Not finished" means that the program gave up or needed longer than 4 to 15 minutes, depending on the size. † Some runs did not finish, and the median leaves them out. "Disk" is how fast that computer's disk could write. [All single results](benchmarks-ci.json), and the [workflow](../.github/workflows/benchmark.yml) that anybody can run again in a copy of this repository. Motrix was measured through the aria2 it contains, with the options of its profiles.

A download counts as finished when the complete file is ready to open. Wormhole hands over files of up to 4 GB while Windows is still writing them to the disk, like many programs. Larger files go straight to the disk.

## Against IDM, FDM, JDownloader and aria2
Wormhole was the fastest in all 11 tests. They were made with Wormhole 0.1.0 and 0.2.0 and have not been repeated since.

| 100 MB file, unless noted | Wormhole | aria2 | FDM | JDownloader | IDM |
|---|---|---|---|---|---|
| The site limits each connection to 2.5 MB/s | **1.9 s** | 2.7 s | 3.1 s | 3.1 s | 7.9 s |
| Same, with a 1 GB file | **5.3 s** | 25.6 s | 27.0 s | 21.5 s | 20.8 s |
| Same, with a 3 GB file | **11.6 s** | 75.5 s | 80.3 s | 61.5 s | 48.4 s |
| Same, with 100 ms delay | **2.3 s** | 2.9 s | 4.2 s | 3.5 s | 8.7 s |
| Same, and connections keep breaking | **1.9 s** | 2.7 s | 3.9 s | 4.1 s | 8.1 s |
| Same, and 1 in 5 connections is very slow | **2.2 s** | 4.3 s | 4.7 s | 21.0 s | 9.6 s |
| Same, and at most 6 connections | **7.1 s** | 7.7 s | 10.2 s | 42.0 s | 10.7 s |
| Your own connection is the limit (100 Mbit/s) | **8.1 s** | 8.4 s | 9.3 s | 8.3 s | 12.3 s |
| Same, at 1 Gbit/s with a 1 GB file | **8.0 s** | 8.8 s | 8.4 s | 8.7 s | 12.6 s |
| Nothing limits the speed, 1 GB file | **1.0 s** | 4.5 s | 2.4 s | 2.1 s | 8.5 s |
| Nothing limits the speed, 3 GB file | **2.6 s** | 13.3 s | 18.3 s | 4.5 s | 21.3 s |

### How it was measured
- On 27 December 2026, with aria2 1.37.0, FDM 6.37, JDownloader 2 and IDM 6.43 (trial), on a Ryzen 7 7730U with Windows 11.
- The rows with a 3 GB file, with your own connection as the limit and without a limit were measured with Wormhole 0.2.0, the others with 0.1.0.
- Each figure is the median of 5 runs. The programs took turns, and the contents of every finished file were checked.
- Each program was set to its own maximum of connections per file: aria2 16, FDM 15, JDownloader 20, IDM 32. Wormhole ran with its normal settings, from the command line.
- The server ran on the same PC and imitated these limits, so that all programs met the same conditions. These are not measurements of real websites, where results vary.
- The test server did not say yet that it can send parts of a file (`Accept-Ranges`). The programs used their full number of connections all the same, as their times with 3 GB show, but some may start a little faster with it.
- Before each download in the newer tests there was a pause, because the SSD is fast only for the first few GB.
- IDM did not finish 2 of its 55 downloads within the time limit (90 s, or 250 s for 3 GB). We do not know why, and left them out of its medians.
- FDM varied a lot with 3 GB and no limit, from 6.8 to 21.6 s.
- JDownloader deliberately waits between connections once a site has refused some, which explains its time with at most 6 connections.

[All single results](benchmarks.json) are in the repository. To repeat the test, [build Wormhole](../CONTRIBUTING.md) and follow the notes at the top of [`scripts/compare.py`](../scripts/compare.py).

## Why Wormhole is faster
- **More connections when they help.** It adds connections while the speed keeps rising, up to 128. IDM, FDM, JDownloader and aria2 stop at 15 to 32. This is the main reason for the lead with large files.
- **Slow connections do not hold it up.** It replaces them, and gives their remaining work to faster ones.
- **It starts quickly.** It begins with 16 connections. IDM began with one and added more over several seconds.

When your own internet connection is the limit, no download manager can go faster than it. The programs are then close together, except for IDM.
