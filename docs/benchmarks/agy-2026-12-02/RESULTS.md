### Per arm

| arm | runs | pass | pass rate | invalid | flaky | cost median | min-max | total | cost/task | in tok (med) | cached tok (med) | out tok (med) | total tok (med) | wall s (med) | quota (med) | keepalive pings | ctx budget ev | routing ev |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| all | 24 | 23 | 96% | 1 | 0 | N/A | N/A | N/A | N/A | 1147004 | 1002706 | 20453 | 1170550 | 247 | 0.50% | 0 | 48 | 0 |
| context_budget | 24 | 23 | 96% | 1 | 0 | N/A | N/A | N/A | N/A | 1109248 | 1003514 | 19899 | 1128843 | 219 | 1.00% | 0 | 48 | 0 |
| off | 24 | 24 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1275767 | 1125998 | 22106 | 1297952 | 256 | 1.00% | 0 | 0 | 0 |
| cache_keepalive | N/A (subscription login, ADR 0054) | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |
| model_routing | N/A (subscription login, ADR 0054) | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - | - |

### Per arm x task

| arm / task | runs | pass | pass rate | invalid | flaky | cost median | min-max | total | cost/task | in tok (med) | cached tok (med) | out tok (med) | total tok (med) | wall s (med) | quota (med) | keepalive pings | ctx budget ev | routing ev |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| all / js-commander-helpgroup | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 823716 | 746442 | 13166 | 836524 | 180 | 0.00% | 0 | 6 | 0 |
| all / js-dayjs-updatelocale | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1082399 | 981104 | 19871 | 1102270 | 239 | 1.00% | 0 | 6 | 0 |
| all / long-1h-worker-poll | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1247869 | 1024307 | 21222 | 1268073 | 3897 | 0.00% | 0 | 6 | 0 |
| all / long-5m-ci-gate | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 921964 | 828266 | 20634 | 941068 | 595 | 1.00% | 0 | 6 | 0 |
| all / py-click-runner-eof | 3 | 2 | 67% | 1 | 0 | N/A | N/A | N/A | N/A | 1687811 | 1553981 | 20271 | 1706951 | 235 | 0.00% | 0 | 6 | 0 |
| all / py-click-show-envvar | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1392304 | 1273890 | 28757 | 1421061 | 244 | 1.00% | 0 | 6 | 0 |
| all / rs-serde-json-wtf8 | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 772614 | 685649 | 24943 | 797557 | 178 | 1.00% | 0 | 6 | 0 |
| all / ts-remeda-funnel-pending | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1456084 | 1344384 | 18027 | 1474111 | 273 | 0.00% | 0 | 6 | 0 |
| context_budget / js-commander-helpgroup | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 857285 | 776085 | 13725 | 871010 | 190 | 0.00% | 0 | 6 | 0 |
| context_budget / js-dayjs-updatelocale | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1089814 | 985861 | 19873 | 1111354 | 200 | 1.00% | 0 | 6 | 0 |
| context_budget / long-1h-worker-poll | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1602344 | 1339625 | 25062 | 1627406 | 3912 | 1.00% | 0 | 6 | 0 |
| context_budget / long-5m-ci-gate | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 888736 | 748025 | 16298 | 905034 | 546 | 1.00% | 0 | 6 | 0 |
| context_budget / py-click-runner-eof | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1667465 | 1539876 | 19925 | 1684884 | 208 | 0.00% | 0 | 6 | 0 |
| context_budget / py-click-show-envvar | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1215036 | 1109769 | 21671 | 1237699 | 190 | 1.00% | 0 | 6 | 0 |
| context_budget / rs-serde-json-wtf8 | 3 | 2 | 67% | 1 | 0 | N/A | N/A | N/A | N/A | 1099311 | 996342 | 20928 | 1120239 | 218 | 1.00% | 0 | 6 | 0 |
| context_budget / ts-remeda-funnel-pending | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1231607 | 1060704 | 20956 | 1250079 | 427 | 1.00% | 0 | 6 | 0 |
| off / js-commander-helpgroup | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 882063 | 797686 | 12804 | 894867 | 187 | 1.00% | 0 | 0 | 0 |
| off / js-dayjs-updatelocale | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1352354 | 1246234 | 22473 | 1373465 | 269 | 0.00% | 0 | 0 | 0 |
| off / long-1h-worker-poll | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1356127 | 1122097 | 21316 | 1377443 | 3885 | 1.00% | 0 | 0 | 0 |
| off / long-5m-ci-gate | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 690802 | 617113 | 14773 | 703943 | 525 | 1.00% | 0 | 0 | 0 |
| off / py-click-runner-eof | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1319675 | 1208250 | 21752 | 1342294 | 201 | 0.00% | 0 | 0 | 0 |
| off / py-click-show-envvar | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1572427 | 1453444 | 30051 | 1602810 | 243 | 1.00% | 0 | 0 | 0 |
| off / rs-serde-json-wtf8 | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 984531 | 890286 | 26321 | 1010852 | 220 | 0.00% | 0 | 0 | 0 |
| off / ts-remeda-funnel-pending | 3 | 3 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 2232750 | 2094260 | 26334 | 2259084 | 589 | 2.00% | 0 | 0 | 0 |

### Per account

| account | runs | pass | pass rate | invalid | flaky | cost median | min-max | total | cost/task | in tok (med) | cached tok (med) | out tok (med) | total tok (med) | wall s (med) | quota (med) | keepalive pings | ctx budget ev | routing ev |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| agy-1 | 18 | 18 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1134176 | 1031423 | 21125 | 1155880 | 237 | 1.00% | 0 | 24 | 0 |
| agy-2 | 18 | 17 | 94% | 1 | 0 | N/A | N/A | N/A | N/A | 1283772 | 1102522 | 20667 | 1305184 | 258 | 1.00% | 0 | 24 | 0 |
| agy-3 | 18 | 18 | 100% | 0 | 0 | N/A | N/A | N/A | N/A | 1123829 | 965250 | 20775 | 1146130 | 236 | 1.00% | 0 | 24 | 0 |
| agy-4 | 18 | 17 | 94% | 1 | 0 | N/A | N/A | N/A | N/A | 1225833 | 1085712 | 20753 | 1246852 | 237 | 1.00% | 0 | 24 | 0 |

pass = hidden tests and suite pass and run not invalid. cost/task = total cost of all runs (failed and invalid included) / passed runs. Token and quota columns are medians per run.
