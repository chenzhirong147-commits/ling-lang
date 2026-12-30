
函数 __elf_exit（码：整数）-》 整数 ｛
    返回 sys_exit（码）
｝

函数 __elf_stdin_line（提示：整数）-》 整数 ｛
    若 提示 ！＝ 0 ｛
        提长 ＝ __elf_str_len（提示）
        若 提长 》 0 ｛ sys_write（1，提示，提长） ｝
    ｝
    容 ＝ 512
    缓 ＝ __elf_alloc（容）
    单 ＝ __elf_alloc（8）
    长 ＝ 0
    遇末 ＝ 0
    循环 1 ｛
        步 ＝ sys_read（0，单，1）
        若 步 《＝ 0 ｛ 遇末 ＝ 1  跳出 ｝
        字 ＝ 读字（单，0）
        若 字 ＝＝ 10 ｛ 跳出 ｝
        若 长 ＋ 2 》 容 ｛
            新容 ＝ 容 × 2
            新缓 ＝ __elf_alloc（新容）
            __elf_memcpy（新缓，缓，长）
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

函数 __elf_sys_pipe（双槽：整数）-》 整数 ｛
    原 ＝ __elf_alloc（8）
    写八（原，0，0）
    码 ＝ sys_pipe（原）
    若 码 《 0 ｛ 返回 码 ｝
    读柄 ＝ 读字（原，0）＋ 读字（原，1）× 256 ＋ 读字（原，2）× 65536 ＋ 读字（原，3）× 16777216
    写柄 ＝ 读字（原，4）＋ 读字（原，5）× 256 ＋ 读字（原，6）× 65536 ＋ 读字（原，7）× 16777216
    写八（双槽，0，读柄）
    写八（双槽，1，写柄）
    返回 0
｝

函数 __elf_sys_fork（）-》 整数 ｛ 返回 sys_fork（） ｝
函数 __elf_sys_dup2（旧：整数，新：整数）-》 整数 ｛ 返回 sys_dup2（旧，新） ｝
函数 __elf_sys_execve（程：整数，参：整数，环：整数）-》 整数 ｛ 返回 sys_execve（程，参，环） ｝
函数 __elf_sys_wait4（子：整数，态：整数，选：整数，资：整数）-》 整数 ｛ 返回 sys_wait4（子，态，选，资） ｝
函数 __elf_sys_read（柄：整数，缓：整数，长：整数）-》 整数 ｛ 返回 sys_read（柄，缓，长） ｝
函数 __elf_sys_write（柄：整数，缓：整数，长：整数）-》 整数 ｛ 返回 sys_write（柄，缓，长） ｝
函数 __elf_sys_close（柄：整数）-》 整数 ｛ 返回 sys_close（柄） ｝
函数 __elf_sys_exit（码：整数）-》 整数 ｛ 返回 sys_exit（码） ｝
函数 __elf_sys_access（路：整数，模：整数）-》 整数 ｛ 返回 sys_access（路，模） ｝
函数 __elf_sys_getpid（）-》 整数 ｛ 返回 sys_getpid（） ｝

函数 __elf_coro_alloc_stack（大小：整数）-》 整数 ｛
    返回 sys_mmap（0，大小，3，34，-1，0）
｝

函数 __elf_ctx_swap（旧栈针：整数，新栈：整数）-》 整数 ｛
    返回 0
｝

函数 __elf_dyn_call_abi（址：整数，浮返：整数，参数：整数，值区：整数，浮区：整数）-》 整数 ｛
    返回 0
｝

函数 __elf_set_nonblock（套：整数，开启：整数）-》 整数 ｛
    若 套 《 0 ｛ 返回 0 ｝
    旧 ＝ sys_fcntl（套，3，0）
    若 旧 《 0 ｛ 返回 0 ｝
    新 ＝ 位或（旧，2048）
    若 开启 ＝＝ 0 ｛
        新 ＝ 位与（旧，位非（2048））
    ｝
    若 sys_fcntl（套，4，新）《 0 ｛ 返回 0 ｝
    返回 1
｝

函数 __elf_sock_poll（监听项：整数，超时毫秒：整数）-》 整数 ｛
    果 ＝ __elf_list_new（0）
    若 监听项 ＝＝ 0 ｛ 返回 果 ｝
    项数 ＝ 读八（监听项，0）
    若 项数 《＝ 0 ｛ 返回 果 ｝
    epfd ＝ sys_epoll_create1（0）
    若 epfd 《 0 ｛ 返回 果 ｝
    evbuf ＝ __elf_alloc（16）
    位 ＝ 0
    有效 ＝ 0
    循环 位 《 项数 ｛
        项 ＝ __elf_list_get（监听项，位）
        若 项 ！＝ 0 ｛
            套 ＝ __elf_map_get（项，“套接字”）
            注 ＝ __elf_map_get（项，“关注”）
            若 注 ＝＝ 0 ｛ 注 ＝ 1 ｝
            事件 ＝ 0
            若 位与（注，1）！＝ 0 ｛ 事件 ＝ 位或（事件，1） ｝
            若 位与（注，2）！＝ 0 ｛ 事件 ＝ 位或（事件，4） ｝
            # struct epoll_event (x86_64 packed 12B): events(4) + data(8)
            __elf_mem_write_int（evbuf，0，事件，4）
            __elf_mem_write_int（evbuf，4，套，8）
            若 sys_epoll_ctl（epfd，1，套，evbuf）＝＝ 0 ｛
                有效 ＋＝ 1
            ｝
        ｝
        位 ＋＝ 1
    ｝
    若 有效 《＝ 0 ｛
        sys_close（epfd）
        返回 果
    ｝
    出缓 ＝ __elf_alloc（项数 × 12 ＋ 16）
    就数 ＝ sys_epoll_wait（epfd，出缓，项数，超时毫秒）
    位 ＝ 0
    循环 位 《 就数 ｛
        偏 ＝ 位 × 12
        反事 ＝ __elf_mem_read_int（出缓，偏，4）
        反套 ＝ __elf_mem_read_int（出缓，偏 ＋ 4，8）
        就 ＝ 0
        若 位与（反事，1）！＝ 0 ｛ 就 ＝ 位或（就，1） ｝
        若 位与（反事，4）！＝ 0 ｛ 就 ＝ 位或（就，2） ｝
        若 位与（反事，24）！＝ 0 ｛ 就 ＝ 位或（就，4） ｝
        项果 ＝ __elf_map_new（）
        __elf_map_set（项果，“套接字”，反套）
        __elf_map_set（项果，“就绪”，就）
        __elf_list_push（果，项果）
        位 ＋＝ 1
    ｝
    sys_close（epfd）
    返回 果
｝

函数 __elf_dlopen（名：整数）-》 整数 ｛
    若 名 ＝＝ 0 ｛ 返回 __elf_plt_dlopen（0，2） ｝
    返回 __elf_plt_dlopen（名，2）
｝

函数 __elf_dlsym（柄：整数，符：整数）-》 整数 ｛
    若 符 ＝＝ 0 ｛ 返回 0 ｝
    返回 __elf_plt_dlsym（柄，符）
｝

函数 __elf_dlclose（柄：整数）-》 整数 ｛
    若 柄 ＝＝ 0 ｛ 返回 0 ｝
    返回 __elf_plt_dlclose（柄）
｝

函数 __elf_make_callback（靶针：整数）-》 整数 ｛
    若 靶针 ＝＝ 0 ｛ 返回 0 ｝
    页 ＝ sys_mmap（0，4096，3，34，-1，0）
    若 页 《＝ 0 ｛ 返回 0 ｝
    # W^X: RW 写入 movabs rax, fn_ptr (48 B8 <8B>); jmp rax (FF E0) -> mprotect(RX)
    __elf_mem_write_int（页，0，47176，2）
    __elf_mem_write_int（页，2，靶针，8）
    __elf_mem_write_int（页，10，57599，2）
    sys_mprotect（页，4096，5）
    返回 页
｝

函数 __elf_is_fp_type_str（型文：整数）-》 整数 ｛
    若 型文 ＝＝ 0 ｛ 返回 0 ｝
    若 __elf_str_eq（型文，“小数”）＝＝ 1 、、 __elf_str_eq（型文，“f64”）＝＝ 1 、、 __elf_str_eq（型文，“浮点”）＝＝ 1 ｛
        返回 1
    ｝
    返回 0
｝

函数 __elf_call_fn_ptr（址：整数，返型：整数，参表：整数，参型表：整数）-》 整数 ｛
    若 址 ＝＝ 0 ｛ 返回 0 ｝
    浮返 ＝ __elf_is_fp_type_str（返型）
    数 ＝ 0
    值区 ＝ 0
    若 参表 ！＝ 0 ｛
        数 ＝ 读八（参表，0）
        值区 ＝ 读八（参表，2）
    ｝
    型数 ＝ 0
    若 参型表 ！＝ 0 ｛ 型数 ＝ 读八（参型表，0） ｝
    浮区 ＝ __elf_alloc（（数 ＋ 1）× 8）
    位 ＝ 0
    循环 位 《 数 ｛
        是浮 ＝ 0
        若 位 《 型数 ｛
            是浮 ＝ __elf_is_fp_type_str（__elf_list_get（参型表，位））
        ｝
        写八（浮区，位，是浮）
        位 ＋＝ 1
    ｝
    返回 __elf_dyn_call_abi（址，浮返，数，值区，浮区）
｝

函数 __elf_ffi_call（库：整数，函名：整数，返型：整数，参列：整数，型列：整数）-》 整数 ｛
    用垫片 ＝ 0
    若 库 ＝＝ 0 ｛ 用垫片 ＝ 1 ｝
    否则 若 __elf_str_eq（库，“libc.so.6”）＝＝ 1 、、 __elf_str_eq（库，“libSystem.B.dylib”）＝＝ 1 、、 __elf_str_eq（库，“libc”）＝＝ 1 ｛
        用垫片 ＝ 1
    ｝
    若 用垫片 ＝＝ 1 ｛
        若 __elf_str_eq（函名，“fopen”）＝＝ 1 ｛
            路径 ＝ __elf_list_get（参列，0）
            模式 ＝ __elf_list_get（参列，1）
            标 ＝ 0
            若 读字（模式，0）＝＝ 119 ｛ 标 ＝ 577 ｝
            否则 若 读字（模式，0）＝＝ 97 ｛ 标 ＝ 1089 ｝
            柄 ＝ sys_open（路径，标，493）
            若 柄 《 0 ｛ 返回 0 ｝
            返回 柄 ＋ 100
        ｝
        若 __elf_str_eq（函名，“fwrite”）＝＝ 1 ｛
            缓 ＝ __elf_list_get（参列，0）
            单 ＝ __elf_list_get（参列，1）
            数 ＝ __elf_list_get（参列，2）
            柄 ＝ __elf_list_get（参列，3）－ 100
            总 ＝ 单 × 数
            已 ＝ 0
            循环 已 《 总 ｛
                写 ＝ sys_write（柄，缓 ＋ 已，总 － 已）
                若 写 《＝ 0 ｛ 跳出 ｝
                已 ＝ 已 ＋ 写
            ｝
            返回 已
        ｝
        若 __elf_str_eq（函名，“fread”）＝＝ 1 ｛
            缓 ＝ __elf_list_get（参列，0）
            单 ＝ __elf_list_get（参列，1）
            数 ＝ __elf_list_get（参列，2）
            柄 ＝ __elf_list_get（参列，3）－ 100
            总 ＝ 单 × 数
            已 ＝ 0
            循环 已 《 总 ｛
                读 ＝ sys_read（柄，缓 ＋ 已，总 － 已）
                若 读 《＝ 0 ｛ 跳出 ｝
                已 ＝ 已 ＋ 读
            ｝
            返回 已
        ｝
        若 __elf_str_eq（函名，“fseek”）＝＝ 1 ｛
            柄 ＝ __elf_list_get（参列，0）－ 100
            偏 ＝ __elf_list_get（参列，1）
            基 ＝ __elf_list_get（参列，2）
            若 sys_lseek（柄，偏，基）《 0 ｛ 返回 -1 ｝
            返回 0
        ｝
        若 __elf_str_eq（函名，“ftell”）＝＝ 1 ｛
            柄 ＝ __elf_list_get（参列，0）－ 100
            返回 sys_lseek（柄，0，1）
        ｝
        若 __elf_str_eq（函名，“fclose”）＝＝ 1 ｛
            柄 ＝ __elf_list_get（参列，0）－ 100
            返回 sys_close（柄）
        ｝
        若 __elf_str_eq（函名，“chmod”）＝＝ 1 ｛
            路径 ＝ __elf_list_get（参列，0）
            权 ＝ __elf_list_get（参列，1）
            返回 sys_chmod（路径，权）
        ｝
        若 __elf_str_eq（函名，“system”）＝＝ 1 ｛
            返回 __elf_system（__elf_list_get（参列，0））
        ｝
        若 __elf_str_eq（函名，“unlink”）＝＝ 1 ｛
            返回 sys_unlink（__elf_list_get（参列，0））
        ｝
        若 __elf_str_eq（函名，“socket”）＝＝ 1 ｛
            返回 sys_socket（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2））
        ｝
        若 __elf_str_eq（函名，“bind”）＝＝ 1 ｛
            返回 sys_bind（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2））
        ｝
        若 __elf_str_eq（函名，“listen”）＝＝ 1 ｛
            返回 sys_listen（__elf_list_get（参列，0），__elf_list_get（参列，1））
        ｝
        若 __elf_str_eq（函名，“accept”）＝＝ 1 ｛
            返回 sys_accept（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2））
        ｝
        若 __elf_str_eq（函名，“connect”）＝＝ 1 ｛
            返回 sys_connect（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2））
        ｝
        若 __elf_str_eq（函名，“send”）＝＝ 1 ｛
            返回 sys_sendto（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2），__elf_list_get（参列，3），0，0）
        ｝
        若 __elf_str_eq（函名，“recv”）＝＝ 1 ｛
            返回 sys_recvfrom（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2），__elf_list_get（参列，3），0，0）
        ｝
        若 __elf_str_eq（函名，“close”）＝＝ 1 ｛
            返回 sys_close（__elf_list_get（参列，0））
        ｝
        若 __elf_str_eq（函名，“setsockopt”）＝＝ 1 ｛
            返回 sys_setsockopt（__elf_list_get（参列，0），__elf_list_get（参列，1），__elf_list_get（参列，2），__elf_list_get（参列，3），__elf_list_get（参列，4））
        ｝
    ｝
    若 函名 ＝＝ 0 ｛ 返回 0 ｝
    库映 ＝ 读全局八（29）
    若 库映 ＝＝ 0 ｛
        库映 ＝ __elf_map_new（）
        写全局八（29，库映）
    ｝
    柄 ＝ 0
    若 库 ！＝ 0 ｛
        柄 ＝ __elf_map_get（库映，库）
        若 柄 ＝＝ 0 ｛
            柄 ＝ __elf_dlopen（库）
            若 柄 ！＝ 0 ｛ __elf_map_set（库映，库，柄） ｝
        ｝
    ｝
    若 柄 ＝＝ 0 ｛ 返回 0 ｝
    靶 ＝ __elf_dlsym（柄，函名）
    若 靶 ＝＝ 0 ｛ 返回 0 ｝
    返回 __elf_call_fn_ptr（靶，返型，参列，型列）
｝
