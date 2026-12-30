
函数 __arm_exit（码：整数）-》 整数 ｛
    返回 sys_arm_exit（码）
｝

函数 __arm_get_args（）-》 整数 ｛
    列 ＝ __arm_list_new（0）
    数 ＝ 读全局八（14）
    表 ＝ 读全局八（15）
    若 数 《＝ 0 、、 数 》 4096 、、 表 ＝＝ 0 ｛ 返回 列 ｝
    位 ＝ 0
    循环 位 《 数 ｛
        项 ＝ 读八（表，位）
        若 项 ！＝ 0 ｛ __arm_list_push（列，项） ｝
        位 ＋＝ 1
    ｝
    返回 列
｝

函数 __arm_get_envp（）-》 整数 ｛
    返回 读全局八（16）
｝

函数 __arm_get_env（名：整数）-》 整数 ｛
    空 ＝ __arm_alloc（8）
    写字（空，0，0）
    环表 ＝ 读全局八（16）
    若 环表 ＝＝ 0 、、 名 ＝＝ 0 ｛ 返回 空 ｝
    名长 ＝ __arm_str_len（名）
    位 ＝ 0
    循环 1 ｛
        项 ＝ 读八（环表，位）
        若 项 ＝＝ 0 ｛ 跳出 ｝
        若 __arm_str_starts（项，名）＝＝ 1 ＆＆ 读字（项，名长）＝＝ 61 ｛
            余长 ＝ __arm_str_len（项 ＋ 名长 ＋ 1）
            复 ＝ __arm_alloc（余长 ＋ 1）
            __arm_memcpy（复，项 ＋ 名长 ＋ 1，余长）
            写字（复，余长，0）
            返回 复
        ｝
        位 ＋＝ 1
    ｝
    返回 空
｝

函数 __arm_stdin_line（提示：整数）-》 整数 ｛
    若 提示 ！＝ 0 ｛
        提长 ＝ __arm_str_len（提示）
        若 提长 》 0 ｛ sys_arm_write（1，提示，提长） ｝
    ｝
    容 ＝ 512
    缓 ＝ __arm_alloc（容）
    单 ＝ __arm_alloc（8）
    长 ＝ 0
    遇末 ＝ 0
    循环 1 ｛
        步 ＝ sys_arm_read（0，单，1）
        若 步 《＝ 0 ｛ 遇末 ＝ 1  跳出 ｝
        字 ＝ 读字（单，0）
        若 字 ＝＝ 10 ｛ 跳出 ｝
        若 长 ＋ 2 》 容 ｛
            新容 ＝ 容 × 2
            新缓 ＝ __arm_alloc（新容）
            __arm_memcpy（新缓，缓，长）
            缓 ＝ 新缓
            容 ＝ 新容
        ｝
        写字（缓，长，字）
        长 ＋＝ 1
    ｝
    若 遇末 ＝＝ 1 ＆＆ 长 ＝＝ 0 ｛
        返回 “__LING_EOF__”
    ｝
    循环 长 》 0 ＆＆ （读字（缓，长 － 1）＝＝ 10 、、 读字（缓，长 － 1）＝＝ 13）｛
        长 －＝ 1
    ｝
    写字（缓，长，0）
    返回 缓
｝

函数 __arm_sys_pipe（双槽：整数）-》 整数 ｛
    若 sys_arm_os_id（）＝＝ 1 ｛
        返回 sys_arm_pipe（双槽）
    ｝
    原 ＝ __arm_alloc（8）
    写八（原，0，0）
    码 ＝ sys_arm_pipe（原）
    若 码 《 0 ｛ 返回 码 ｝
    读柄 ＝ 读字（原，0）＋ 读字（原，1）× 256 ＋ 读字（原，2）× 65536 ＋ 读字（原，3）× 16777216
    写柄 ＝ 读字（原，4）＋ 读字（原，5）× 256 ＋ 读字（原，6）× 65536 ＋ 读字（原，7）× 16777216
    写八（双槽，0，读柄）
    写八（双槽，1，写柄）
    返回 0
｝

函数 __arm_sys_fork（）-》 整数 ｛
    若 sys_arm_os_id（）＝＝ 1 ｛ 返回 sys_arm_fork（） ｝
    返回 sys_arm_fork（17，0，0，0，0）
｝
函数 __arm_sys_dup2（旧：整数，新：整数）-》 整数 ｛
    若 旧 ＝＝ 新 ｛ 返回 新 ｝
    返回 sys_arm_dup2（旧，新）
｝
函数 __arm_sys_execve（程：整数，参：整数，环：整数）-》 整数 ｛ 返回 sys_arm_execve（程，参，环） ｝
函数 __arm_sys_wait4（子：整数，态：整数，选：整数，资：整数）-》 整数 ｛ 返回 sys_arm_wait4（子，态，选，资） ｝
函数 __arm_sys_read（柄：整数，缓：整数，长：整数）-》 整数 ｛ 返回 sys_arm_read（柄，缓，长） ｝
函数 __arm_sys_write（柄：整数，缓：整数，长：整数）-》 整数 ｛ 返回 sys_arm_write（柄，缓，长） ｝
函数 __arm_sys_close（柄：整数）-》 整数 ｛ 返回 sys_arm_close（柄） ｝
函数 __arm_sys_exit（码：整数）-》 整数 ｛ 返回 sys_arm_exit（码） ｝
函数 __arm_sys_access（路：整数，模：整数）-》 整数 ｛ 返回 sys_arm_access（路，模） ｝
函数 __arm_sys_getpid（）-》 整数 ｛ 返回 sys_arm_getpid（） ｝

函数 __arm_system（命令：整数）-》 整数 ｛
    子 ＝ __arm_sys_fork（）
    若 子 ＝＝ 0 ｛
        参 ＝ __arm_alloc（32）
        写八（参，0，“/bin/sh”）
        写八（参，1，“-c”）
        写八（参，2，命令）
        写八（参，3，0）
        环 ＝ __arm_get_envp（）
        若 环 ＝＝ 0 ｛
            环 ＝ __arm_alloc（16）
            写八（环，0，0）
        ｝
        sys_arm_execve（“/bin/sh”，参，环）
        sys_arm_exit（127）
    ｝
    若 子 《 0 ｛ 返回 -1 ｝
    态 ＝ __arm_alloc（16）
    sys_arm_wait4（子，态，0，0）
    原 ＝ 读八（态，0）
    返回 （原 ÷ 256）％ 256
｝

函数 __arm_dlopen（名：整数）-》 整数 ｛
    若 __arm_is_dynamic（）＝＝ 1 ｛
        若 名 ＝＝ 0 、、 __arm_str_len（名）＝＝ 0 ｛
            返回 __arm_plt_dlopen（0，2）
        ｝
        柄 ＝ __arm_plt_dlopen（名，2）
        若 柄 ＝＝ 0 ＆＆ sys_arm_os_id（）＝＝ 1 ＆＆ __arm_str_eq（名，“libSystem.B.dylib”）＝＝ 1 ｛
            柄 ＝ __arm_plt_dlopen（“/usr/lib/libSystem.B.dylib”，2）
        ｝
        若 柄 ！＝ 0 ｛ 返回 柄 ｝
    ｝
    若 sys_arm_os_id（）＝＝ 1 ＆＆ __arm_str_eq（名，“libSystem.B.dylib”）＝＝ 1 ｛
        返回 1
    ｝
    返回 0
｝

函数 __arm_dlsym（柄：整数，符名：整数）-》 整数 ｛
    若 符名 ＝＝ 0 ｛ 返回 0 ｝
    若 __arm_is_dynamic（）＝＝ 1 ｛
        实柄 ＝ 柄
        若 实柄 ＝＝ 0 ＆＆ sys_arm_os_id（）＝＝ 1 ｛
            实柄 ＝ -2
        ｝
        返回 __arm_plt_dlsym（实柄，符名）
    ｝
    返回 0
｝

函数 __arm_dlclose（柄：整数）-》 整数 ｛
    若 柄 ＝＝ 0 、、 柄 ＝＝ 1 、、 柄 ＝＝ -2 ｛ 返回 0 ｝
    若 __arm_is_dynamic（）＝＝ 1 ｛
        返回 __arm_plt_dlclose（柄）
    ｝
    返回 0
｝

函数 __arm_make_callback（函针：整数）-》 整数 ｛
    若 函针 ＝＝ 0 ｛ 返回 0 ｝
    若 sys_arm_os_id（）＝＝ 1 ｛
        # macOS ARM64: MAP_ANON|MAP_PRIVATE|MAP_JIT = 0x1802 (6146), PROT_RWX = 7
        缓 ＝ sys_arm_mmap（0，4096，7，6146，-1，0）
        若 缓 《＝ 0 ｛ 返回 0 ｝
        护 ＝ __arm_dlsym（-2，“pthread_jit_write_protect_np”）
        若 护 ！＝ 0 ｛ 原生调址（护，0） ｝
        # LDR X16, #8 (0x58000050 = 1476395088); BR X16 (0xD61F0200 = 3592356352); .quad fn_ptr
        __arm_mem_write_int（缓，0，1476395088，4）
        __arm_mem_write_int（缓，4，3592356352，4）
        __arm_mem_write_int（缓，8，函针，8）
        若 护 ！＝ 0 ｛ 原生调址（护，1） ｝
        刷 ＝ __arm_dlsym（-2，“sys_icache_invalidate”）
        若 刷 ！＝ 0 ｛ 原生调址（刷，缓，16） ｝
        返回 缓
    ｝
    # Linux AArch64: mmap(RW) -> write LDR X16,#8; BR X16; .quad fn_ptr -> mprotect(RX)
    缓 ＝ sys_arm_mmap（0，4096，3，34，-1，0）
    若 缓 《＝ 0 ｛ 返回 0 ｝
    __arm_mem_write_int（缓，0，1476395088，4）
    __arm_mem_write_int（缓，4，3592356352，4）
    __arm_mem_write_int（缓，8，函针，8）
    sys_arm_mprotect（缓，4096，5）
    返回 缓
｝

函数 __arm_call_fn_ptr（址：整数，返型：整数，参表：整数，参型表：整数）-》 整数 ｛
    若 址 ＝＝ 0 ｛ 返回 0 ｝
    返回 __arm_dyn_call（址，返型，参表，参型表）
｝

函数 __arm_ffi_call（库：整数，函名：整数，返型：整数，参列：整数，型列：整数）-》 整数 ｛
    若 __arm_str_eq（函名，“fopen”）＝＝ 1 ｛
        路径 ＝ __arm_list_get（参列，0）
        模式 ＝ __arm_list_get（参列，1）
        标 ＝ 0
        若 读字（模式，0）＝＝ 119 ｛
            若 sys_arm_os_id（）＝＝ 1 ｛ 标 ＝ 1537 ｝ 否则 ｛ 标 ＝ 577 ｝
        ｝ 否则 若 读字（模式，0）＝＝ 97 ｛
            若 sys_arm_os_id（）＝＝ 1 ｛ 标 ＝ 521 ｝ 否则 ｛ 标 ＝ 1089 ｝
        ｝
        柄 ＝ sys_arm_open（路径，标，493）
        若 柄 《 0 ｛ 返回 0 ｝
        返回 柄 ＋ 100
    ｝
    若 __arm_str_eq（函名，“fwrite”）＝＝ 1 ｛
        缓 ＝ __arm_list_get（参列，0）
        单 ＝ __arm_list_get（参列，1）
        数 ＝ __arm_list_get（参列，2）
        柄 ＝ __arm_list_get（参列，3）－ 100
        总 ＝ 单 × 数
        已 ＝ 0
        循环 已 《 总 ｛
            写 ＝ sys_arm_write（柄，缓 ＋ 已，总 － 已）
            若 写 《＝ 0 ｛ 跳出 ｝
            已 ＝ 已 ＋ 写
        ｝
        返回 已
    ｝
    若 __arm_str_eq（函名，“fread”）＝＝ 1 ｛
        缓 ＝ __arm_list_get（参列，0）
        单 ＝ __arm_list_get（参列，1）
        数 ＝ __arm_list_get（参列，2）
        柄 ＝ __arm_list_get（参列，3）－ 100
        总 ＝ 单 × 数
        已 ＝ 0
        循环 已 《 总 ｛
            读 ＝ sys_arm_read（柄，缓 ＋ 已，总 － 已）
            若 读 《＝ 0 ｛ 跳出 ｝
            已 ＝ 已 ＋ 读
        ｝
        返回 已
    ｝
    若 __arm_str_eq（函名，“fseek”）＝＝ 1 ｛
        柄 ＝ __arm_list_get（参列，0）－ 100
        偏 ＝ __arm_list_get（参列，1）
        基 ＝ __arm_list_get（参列，2）
        若 sys_arm_lseek（柄，偏，基）《 0 ｛ 返回 -1 ｝
        返回 0
    ｝
    若 __arm_str_eq（函名，“ftell”）＝＝ 1 ｛
        柄 ＝ __arm_list_get（参列，0）－ 100
        返回 sys_arm_lseek（柄，0，1）
    ｝
    若 __arm_str_eq（函名，“fclose”）＝＝ 1 ｛
        柄 ＝ __arm_list_get（参列，0）－ 100
        返回 sys_arm_close（柄）
    ｝
    若 __arm_str_eq（函名，“chmod”）＝＝ 1 ｛
        路径 ＝ __arm_list_get（参列，0）
        权 ＝ __arm_list_get（参列，1）
        返回 sys_arm_chmod（路径，权）
    ｝
    若 __arm_str_eq（函名，“system”）＝＝ 1 ｛
        返回 __arm_system（__arm_list_get（参列，0））
    ｝
    若 __arm_str_eq（函名，“unlink”）＝＝ 1 ｛
        返回 sys_arm_unlink（__arm_list_get（参列，0））
    ｝
    若 __arm_str_eq（函名，“socket”）＝＝ 1 ｛
        返回 sys_arm_socket（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2））
    ｝
    若 __arm_str_eq（函名，“bind”）＝＝ 1 ｛
        返回 sys_arm_bind（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2））
    ｝
    若 __arm_str_eq（函名，“listen”）＝＝ 1 ｛
        返回 sys_arm_listen（__arm_list_get（参列，0），__arm_list_get（参列，1））
    ｝
    若 __arm_str_eq（函名，“accept”）＝＝ 1 ｛
        返回 sys_arm_accept（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2））
    ｝
    若 __arm_str_eq（函名，“connect”）＝＝ 1 ｛
        返回 sys_arm_connect（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2））
    ｝
    若 __arm_str_eq（函名，“send”）＝＝ 1 ｛
        返回 sys_arm_sendto（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2），__arm_list_get（参列，3），0，0）
    ｝
    若 __arm_str_eq（函名，“recv”）＝＝ 1 ｛
        返回 sys_arm_recvfrom（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2），__arm_list_get（参列，3），0，0）
    ｝
    若 __arm_str_eq（函名，“close”）＝＝ 1 ｛
        返回 sys_arm_close（__arm_list_get（参列，0））
    ｝
    若 __arm_str_eq（函名，“setsockopt”）＝＝ 1 ｛
        返回 sys_arm_setsockopt（__arm_list_get（参列，0），__arm_list_get（参列，1），__arm_list_get（参列，2），__arm_list_get（参列，3），__arm_list_get（参列，4））
    ｝
    若 __arm_is_dynamic（）＝＝ 1 ＆＆ 函名 ！＝ 0 ｛
        缓图 ＝ 读全局八（28）
        若 缓图 ＝＝ 0 ｛
            缓图 ＝ __arm_map_new（）
            写全局八（28，缓图）
        ｝
        库键 ＝ “0”
        若 库 ！＝ 0 ＆＆ __arm_str_len（库）》 0 ｛ 库键 ＝ 库 ｝
        全键 ＝ __arm_str_concat（库键，__arm_str_concat（“::”，函名））
        函针 ＝ __arm_map_get（缓图，全键）
        若 函针 ＝＝ 0 ｛
            库柄 ＝ __arm_map_get（缓图，库键）
            若 库柄 ＝＝ 0 ｛
                若 库 ！＝ 0 ＆＆ __arm_str_len（库）》 0 ｛
                    库柄 ＝ __arm_dlopen（库）
                ｝ 否则 若 sys_arm_os_id（）＝＝ 1 ｛
                    库柄 ＝ -2
                ｝
                若 库柄 ！＝ 0 ｛
                    __arm_map_set（缓图，库键，库柄）
                ｝
            ｝
            若 库柄 ！＝ 0 、、 __arm_str_eq（库键，“0”）＝＝ 1 ｛
                函针 ＝ __arm_dlsym（库柄，函名）
                若 函针 ！＝ 0 ｛
                    __arm_map_set（缓图，全键，函针）
                ｝
            ｝
        ｝
        若 函针 ！＝ 0 ｛
            返回 __arm_call_fn_ptr（函针，返型，参列，型列）
        ｝
    ｝
    返回 0
｝
