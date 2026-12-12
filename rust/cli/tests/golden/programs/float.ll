define i32 @main(i32 %argc, ptr %argv) {
start:
  %d = sitofp i32 %argc to double
  ret i32 0
}
