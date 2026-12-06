; Pruned by detrytus ll from prog-e208a8a85bdcbf3d.ll, core-39b1331322364748.ll, alloc-ec1d0a77e9a7de64.ll: what main reaches.

@alloc_49a1e817e911805af64bbc7efb390101 = private unnamed_addr constant [1 x i8] c"\0A", align 1, !guid !1
@_RNvCsagqHhwTJjZU_4prog5FAILS.0 = internal unnamed_addr global i32 0, align 4, !guid !0
@alloc_f3040e482c763fb202d2d8fec27036a7 = private unnamed_addr constant [10 x i8] c"wadd wraps", align 1, !guid !2
@alloc_62d3a3b8eb2c19583b4582b6bc56194f = private unnamed_addr constant [10 x i8] c"wsub wraps", align 1, !guid !3
@alloc_39900b6957ff337ae18a978cbf46dc2c = private unnamed_addr constant [4 x i8] c"wadd", align 1, !guid !4
@alloc_84ab3146e1b27e756daa1f451c071c6c = private unnamed_addr constant [4 x i8] c"wsub", align 1, !guid !5
@alloc_fa386a3fe8b028c04ee8eac40404ecc0 = private unnamed_addr constant [6 x i8] c"negate", align 1, !guid !6
@alloc_76cc6ce6afa72d598ad9e1ec9b2c53c9 = private unnamed_addr constant [10 x i8] c"wmul wraps", align 1, !guid !7
@alloc_2632f01929ac504b73421b31e1eac914 = private unnamed_addr constant [5 x i8] c"wmulh", align 1, !guid !8
@alloc_90a395a0452daf95fa5c3bf146a8990d = private unnamed_addr constant [7 x i8] c"product", align 1, !guid !9
@alloc_a76d88526a71a64bcad0157224cf3fef = private unnamed_addr constant [10 x i8] c"wmul small", align 1, !guid !10
@alloc_3dfb51cb2a9ce65f7f635623a02b2659 = private unnamed_addr constant [11 x i8] c"wmulh small", align 1, !guid !11
@alloc_d60225d4a02bea7ea7d38eb2d4382565 = private unnamed_addr constant [14 x i8] c"wdiv truncates", align 1, !guid !12
@alloc_4d8c3c9de88420a3c50ea2d8539b33d9 = private unnamed_addr constant [18 x i8] c"wrem dividend sign", align 1, !guid !13
@alloc_84ea89fbe6a99f686eaf55af595cb6fc = private unnamed_addr constant [12 x i8] c"wdiv by zero", align 1, !guid !14
@alloc_3401eb140fe61996f4a1733b464ef5c3 = private unnamed_addr constant [12 x i8] c"wrem by zero", align 1, !guid !15
@alloc_c643d600baa252699200540bbbf26649 = private unnamed_addr constant [7 x i8] c"wcmp lt", align 1, !guid !16
@alloc_9e3e53c54dde65a790f3aca6ab6d6ca7 = private unnamed_addr constant [7 x i8] c"wcmp eq", align 1, !guid !17
@alloc_d09f1bed8c254d2d48951b055a9ceab6 = private unnamed_addr constant [7 x i8] c"wcmp gt", align 1, !guid !18
@alloc_ea339fc8f7007b90f264629d029d1a69 = private unnamed_addr constant [4 x i8] c"wmin", align 1, !guid !19
@alloc_cd7ce2a9238d03ffebc1b24f9e1c6094 = private unnamed_addr constant [4 x i8] c"wmax", align 1, !guid !20
@alloc_5b05537cef3e5b1d2469d0bb6ac6138f = private unnamed_addr constant [4 x i8] c"tmin", align 1, !guid !21
@alloc_3ba363a9ff5d16985f75ad4dcea1e250 = private unnamed_addr constant [4 x i8] c"tmax", align 1, !guid !22
@alloc_c445f67eb552fc5f73bc8cdaf14b741f = private unnamed_addr constant [10 x i8] c"tmin mixed", align 1, !guid !23
@alloc_d62f159fb4b2927d29f7dc671023a3bd = private unnamed_addr constant [10 x i8] c"tmax mixed", align 1, !guid !24
@alloc_5e00207883e53233c06d7def523a9436 = private unnamed_addr constant [8 x i8] c"wsh left", align 1, !guid !25
@alloc_8209d929c6b37874f715cafbcdff01a2 = private unnamed_addr constant [9 x i8] c"wsh right", align 1, !guid !26
@alloc_104cdf684bb41623e5cd6c61ace6ca85 = private unnamed_addr constant [9 x i8] c"wsh wraps", align 1, !guid !27

define dso_local noundef i32 @main(i32 noundef %_argc, ptr nofree noundef readnone captures(none) %_argv) unnamed_addr #1 !guid !32 {
start:
  %_5 = tail call noundef i64 @detrytus.wadd(i64 noundef 3812798742493, i64 noundef 1) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_f3040e482c763fb202d2d8fec27036a7, i32 noundef 10, i64 noundef %_5, i64 noundef -3812798742493) #3
  %_8 = tail call noundef i64 @detrytus.wsub(i64 noundef -3812798742493, i64 noundef 1) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_62d3a3b8eb2c19583b4582b6bc56194f, i32 noundef 10, i64 noundef %_8, i64 noundef 3812798742493) #3
  %_11 = tail call noundef i64 @detrytus.wadd(i64 noundef 40, i64 noundef -2) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_39900b6957ff337ae18a978cbf46dc2c, i32 noundef 4, i64 noundef %_11, i64 noundef 38) #3
  %_14 = tail call noundef i64 @detrytus.wsub(i64 noundef 40, i64 noundef 42) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_84ab3146e1b27e756daa1f451c071c6c, i32 noundef 4, i64 noundef %_14, i64 noundef -2) #3
  %_17 = tail call noundef i64 @detrytus.wsub(i64 noundef 0, i64 noundef 7) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_fa386a3fe8b028c04ee8eac40404ecc0, i32 noundef 6, i64 noundef %_17, i64 noundef -7) #3
  %lo = tail call noundef i64 @detrytus.wmul(i64 noundef 2000000, i64 noundef 3000000) #3
  %hi = tail call noundef i64 @detrytus.wmulh(i64 noundef 2000000, i64 noundef 3000000) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_76cc6ce6afa72d598ad9e1ec9b2c53c9, i32 noundef 10, i64 noundef %lo, i64 noundef -1625597484987) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_2632f01929ac504b73421b31e1eac914, i32 noundef 5, i64 noundef %hi, i64 noundef 1) #3
  %_26 = sext i64 %hi to i128
  %_25 = mul nsw i128 %_26, 7625597484987
  %_27 = sext i64 %lo to i128
  %exact = add nsw i128 %_25, %_27
  %_31 = icmp eq i128 %exact, 6000000000000
  %_30 = zext i1 %_31 to i64
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_90a395a0452daf95fa5c3bf146a8990d, i32 noundef 7, i64 noundef %_30, i64 noundef 1) #3
  %_34 = tail call noundef i64 @detrytus.wmul(i64 noundef -6, i64 noundef 7) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_a76d88526a71a64bcad0157224cf3fef, i32 noundef 10, i64 noundef %_34, i64 noundef -42) #3
  %_37 = tail call noundef i64 @detrytus.wmulh(i64 noundef -6, i64 noundef 7) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_3dfb51cb2a9ce65f7f635623a02b2659, i32 noundef 11, i64 noundef %_37, i64 noundef 0) #3
  %_40 = tail call noundef i64 @detrytus.wdiv(i64 noundef -7, i64 noundef 2) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_d60225d4a02bea7ea7d38eb2d4382565, i32 noundef 14, i64 noundef %_40, i64 noundef -3) #3
  %_43 = tail call noundef i64 @detrytus.wrem(i64 noundef -7, i64 noundef 2) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_4d8c3c9de88420a3c50ea2d8539b33d9, i32 noundef 18, i64 noundef %_43, i64 noundef -1) #3
  %_46 = tail call noundef i64 @detrytus.wdiv(i64 noundef 5, i64 noundef 0) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_84ea89fbe6a99f686eaf55af595cb6fc, i32 noundef 12, i64 noundef %_46, i64 noundef 0) #3
  %_49 = tail call noundef i64 @detrytus.wrem(i64 noundef 5, i64 noundef 0) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_3401eb140fe61996f4a1733b464ef5c3, i32 noundef 12, i64 noundef %_49, i64 noundef 5) #3
  %_53 = tail call noundef i32 @detrytus.wcmp(i64 noundef -1, i64 noundef 1) #3
  %_52 = sext i32 %_53 to i64
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_c643d600baa252699200540bbbf26649, i32 noundef 7, i64 noundef %_52, i64 noundef -1) #3
  %_57 = tail call noundef i32 @detrytus.wcmp(i64 noundef 4, i64 noundef 4) #3
  %_56 = sext i32 %_57 to i64
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_9e3e53c54dde65a790f3aca6ab6d6ca7, i32 noundef 7, i64 noundef %_56, i64 noundef 0) #3
  %_61 = tail call noundef i32 @detrytus.wcmp(i64 noundef 3812798742493, i64 noundef -3812798742493) #3
  %_60 = sext i32 %_61 to i64
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_d09f1bed8c254d2d48951b055a9ceab6, i32 noundef 7, i64 noundef %_60, i64 noundef 1) #3
  %_64 = tail call noundef i64 @detrytus.wmin(i64 noundef -5, i64 noundef 3) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_ea339fc8f7007b90f264629d029d1a69, i32 noundef 4, i64 noundef %_64, i64 noundef -5) #3
  %_67 = tail call noundef i64 @detrytus.wmax(i64 noundef -5, i64 noundef 3) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_cd7ce2a9238d03ffebc1b24f9e1c6094, i32 noundef 4, i64 noundef %_67, i64 noundef 3) #3
  %_70 = tail call noundef i64 @detrytus.tmin(i64 noundef 13, i64 noundef -13) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_5b05537cef3e5b1d2469d0bb6ac6138f, i32 noundef 4, i64 noundef %_70, i64 noundef -13) #3
  %_73 = tail call noundef i64 @detrytus.tmax(i64 noundef 13, i64 noundef -13) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_3ba363a9ff5d16985f75ad4dcea1e250, i32 noundef 4, i64 noundef %_73, i64 noundef 13) #3
  %_76 = tail call noundef i64 @detrytus.tmin(i64 noundef 4, i64 noundef 2) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_c445f67eb552fc5f73bc8cdaf14b741f, i32 noundef 10, i64 noundef %_76, i64 noundef 2) #3
  %_79 = tail call noundef i64 @detrytus.tmax(i64 noundef 4, i64 noundef 2) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_d62f159fb4b2927d29f7dc671023a3bd, i32 noundef 10, i64 noundef %_79, i64 noundef 4) #3
  %_82 = tail call noundef i64 @detrytus.wsh(i64 noundef 1, i32 noundef 3) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_5e00207883e53233c06d7def523a9436, i32 noundef 8, i64 noundef %_82, i64 noundef 27) #3
  %_85 = tail call noundef i64 @detrytus.wsh(i64 noundef 27, i32 noundef -3) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_8209d929c6b37874f715cafbcdff01a2, i32 noundef 9, i64 noundef %_85, i64 noundef 1) #3
  %_88 = tail call noundef i64 @detrytus.wsh(i64 noundef 3812798742493, i32 noundef 1) #3
; call prog::check
  tail call fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(address, read_provenance) @alloc_104cdf684bb41623e5cd6c61ace6ca85, i32 noundef 9, i64 noundef %_88, i64 noundef 3812798742492) #3
  %_0 = load i32, ptr @_RNvCsagqHhwTJjZU_4prog5FAILS.0, align 4, !noundef !31
  ret i32 %_0
}

define internal fastcc void @_RNvCsagqHhwTJjZU_4prog5check(ptr noalias nofree noundef nonnull readonly captures(none) %name.0, i32 noundef range(i32 4, 19) %name.1, i64 noundef %got, i64 noundef range(i64 -3812798742493, 3812798742494) %want) unnamed_addr #0 !guid !30 {
start:
  %_4.not = icmp eq i64 %got, %want
  br i1 %_4.not, label %bb6, label %bb1

bb6:                                              ; preds = %bb1, %start
  ret void

bb1:                                              ; preds = %start
  %_5 = tail call noundef i32 @write(i32 noundef 1, ptr noundef nonnull %name.0, i32 noundef %name.1) #3
  %_8 = tail call noundef i32 @write(i32 noundef 1, ptr noundef nonnull @alloc_49a1e817e911805af64bbc7efb390101, i32 noundef 1) #3
  %0 = load i32, ptr @_RNvCsagqHhwTJjZU_4prog5FAILS.0, align 4, !noundef !31
  %1 = add i32 %0, 1
  store i32 %1, ptr @_RNvCsagqHhwTJjZU_4prog5FAILS.0, align 4
  br label %bb6
}

declare dso_local noundef i64 @detrytus.tmax(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.tmin(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wadd(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i32 @detrytus.wcmp(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wdiv(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wmax(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wmin(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wmul(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wmulh(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wrem(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wsh(i64 noundef, i32 noundef) unnamed_addr #1
declare dso_local noundef i64 @detrytus.wsub(i64 noundef, i64 noundef) unnamed_addr #1
declare dso_local noundef i32 @write(i32 noundef, ptr noundef readonly captures(none), i32 noundef) unnamed_addr #2
