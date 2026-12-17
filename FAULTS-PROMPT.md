Write gRPC contracts, and HID vendor-defined reports and implement daemon for error reporting (both orientation and position modules; position module is not present in the source three, it is developed by another person). You should add ways to represent the following errors (more may come in future):
1. Sensor connection out of range (with specification of sensor ID: MLX or TLE for orientation module and sensor number 1..=5 for position module)
2. Sensor reports ivalid data (with specification of sensor ID). Document your messages and RPCs.

Use infrastructure in the hid/main.cpp file to edit the report descriptor. Use `make hid-descriptor` to re-generate it.