# Test data

Made by a node on a private test chain (regtest):

| File | What it is | SHA-256 |
| --- | --- | --- |
| `regtest-114.dat` | the coins after block 114, by `dumptxoutset` | `d42298bdf5dd4b8c9810516602d763f059051242e7dd3b0ae17669e28620e031` |
| `regtest-119.dat` | the coins after block 119, by `dumptxoutset` | `88ae47e5052ffb0936fba7efedbf8a503a0e780d77c850ee43eccf1825cebeea` |
| `regtest-blocks-115-119.hex` | the five blocks between them, one per line | `15c2c162ed9bf1b386da0b17e1f792f218f336a02965462822f42268ad78448e` |

One transaction has 16,600 outputs, so that their order in the file is not that of their numbers. Another pays to every kind of script that nodes keep in a short form, and to the closest scripts that they do not. The five blocks spend outputs on both sides of the limits.
