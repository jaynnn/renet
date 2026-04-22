//! Component 模块

use std::any::{Any, TypeId};

/// Component trait — 任何 'static + Send + Sync 类型自动实现
pub trait Component: Any + Send + Sync + 'static {}
impl<T: Any + Send + Sync + 'static> Component for T {}

/// Component 类型 ID
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ComponentId(pub TypeId);

impl ComponentId {
    #[inline]
    pub fn of<T: Component>() -> Self {
        Self(TypeId::of::<T>())
    }
}

/// 类型擦除的列存储（连续内存，每个 Component 一个 Vec<u8>）
pub(crate) struct Column {
    /// 元素大小（字节）
    pub item_size: usize,
    /// 连续内存
    pub data: Vec<u8>,
    /// drop 函数（用于正确析构）
    pub drop_fn: unsafe fn(*mut u8),
}

impl Column {
    pub fn new<T: Component>() -> Self {
        Self {
            item_size: std::mem::size_of::<T>(),
            data: Vec::new(),
            drop_fn: |ptr| unsafe {
                std::ptr::drop_in_place(ptr as *mut T);
            },
        }
    }

    /// 追加一个元素
    pub fn push<T: Component>(&mut self, value: T) {
        let size = std::mem::size_of::<T>();
        let old_len = self.data.len();
        self.data.resize(old_len + size, 0);
        unsafe {
            let dst = self.data.as_mut_ptr().add(old_len) as *mut T;
            std::ptr::write(dst, value);
        }
    }

    /// 获取第 index 个元素的不可变引用
    #[inline]
    pub fn get<T: Component>(&self, index: usize) -> &T {
        unsafe {
            let ptr = self.data.as_ptr().add(index * self.item_size) as *const T;
            &*ptr
        }
    }

    /// 获取第 index 个元素的可变引用
    #[inline]
    pub fn get_mut<T: Component>(&mut self, index: usize) -> &mut T {
        unsafe {
            let ptr = self.data.as_mut_ptr().add(index * self.item_size) as *mut T;
            &mut *ptr
        }
    }

    /// 获取原始指针（不可变）
    #[inline]
    pub fn get_ptr(&self, index: usize) -> *const u8 {
        unsafe { self.data.as_ptr().add(index * self.item_size) }
    }

    /// 获取原始指针（可变）
    #[inline]
    pub fn get_ptr_mut(&mut self, index: usize) -> *mut u8 {
        unsafe { self.data.as_mut_ptr().add(index * self.item_size) }
    }

    /// swap_remove 第 index 个元素（不调用 drop，由调用方负责）
    pub fn swap_remove_no_drop(&mut self, index: usize) {
        let len = self.data.len() / self.item_size;
        if index < len - 1 {
            let last = len - 1;
            unsafe {
                let src = self.data.as_ptr().add(last * self.item_size);
                let dst = self.data.as_mut_ptr().add(index * self.item_size);
                std::ptr::copy_nonoverlapping(src, dst, self.item_size);
            }
        }
        self.data.truncate(self.data.len() - self.item_size);
    }

    /// drop 并 swap_remove 第 index 个元素
    pub fn swap_remove_drop(&mut self, index: usize) {
        let ptr = self.get_ptr_mut(index);
        unsafe { (self.drop_fn)(ptr) };
        self.swap_remove_no_drop(index);
    }

    /// 元素数量
    #[inline]
    pub fn len(&self) -> usize {
        if self.item_size == 0 { 0 } else { self.data.len() / self.item_size }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for Column {
    fn drop(&mut self) {
        if self.item_size == 0 { return; }
        let len = self.data.len() / self.item_size;
        for i in 0..len {
            let ptr = unsafe { self.data.as_mut_ptr().add(i * self.item_size) };
            unsafe { (self.drop_fn)(ptr) };
        }
        // Vec<u8> 的 drop 会释放内存，但不会再次调用元素的 drop
        // 我们已经手动 drop 了所有元素，所以需要清空 data 防止双重 drop
        // 实际上 Vec<u8> drop 只释放内存，不调用 u8 的 drop（u8 是 Copy），所以安全
    }
}
