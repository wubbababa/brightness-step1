//! 亮度面板后端：优先 WMI（笔记本内置屏的标准通道，上一版只用 dxva2 时
//! 很多内置屏枚举不到，双击后直接退出、看起来“什么都没有”，就是这个原因），
//! WMI 找不到设备时再退回 dxva2（brightness 库，主要覆盖外接显示器）。

pub trait Panel: Send {
    fn name(&self) -> String;
    fn backend(&self) -> &'static str;
    fn get(&self) -> Result<u32, String>;
    fn set(&self, value: u32) -> Result<(), String>;
}

/// 枚举可用面板：返回 [WMI（主）, dxva2 设备（备用）…]，
/// worker 只用第一个读/判定，其余只在主通道写入未生效时拿来补写。
pub fn open_panels() -> Result<Vec<Box<dyn Panel>>, String> {
    let mut out: Vec<Box<dyn Panel>> = Vec::new();
    #[cfg(windows)]
    {
        match wmi::WmiPanel::open() {
            Ok(p) => {
                crate::log_line(format!("WMI 通道可用：{}", p.name()));
                out.push(Box::new(p));
            }
            Err(e) => crate::log_line(format!("WMI 通道不可用：{e}")),
        }
    }
    match dxva::open() {
        Ok(devs) => {
            for d in devs {
                crate::log_line(format!("dxva2 通道可用：{}", d.name()));
                out.push(d);
            }
        }
        Err(e) => crate::log_line(format!("dxva2 通道不可用：{e}")),
    }
    if out.is_empty() {
        return Err(
            "没有找到可控制的亮度设备：WMI 和 dxva2 都没有返回设备。\
             常见于台式机外接显示器不向 Windows 报告亮度，或显卡驱动未提供亮度接口。"
                .into(),
        );
    }
    Ok(out)
}

mod dxva {
    use super::Panel;
    use brightness::blocking::{brightness_devices, Brightness, BrightnessDevice};

    pub struct DxvaPanel(BrightnessDevice);

    impl Panel for DxvaPanel {
        fn name(&self) -> String {
            self.0.device_name().unwrap_or_else(|_| "显示器".into())
        }
        fn backend(&self) -> &'static str {
            "dxva2"
        }
        fn get(&self) -> Result<u32, String> {
            self.0.get().map_err(|e| e.to_string())
        }
        fn set(&self, value: u32) -> Result<(), String> {
            self.0.set(value).map_err(|e| e.to_string())
        }
    }

    pub fn open() -> Result<Vec<Box<dyn Panel>>, String> {
        let devs: Vec<BrightnessDevice> = brightness_devices()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("枚举亮度设备失败：{e}"))?;
        Ok(devs.into_iter().map(|d| Box::new(DxvaPanel(d)) as Box<dyn Panel>).collect())
    }
}

#[cfg(windows)]
mod wmi {
    use super::Panel;
    use windows::core::{w, BSTR, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket,
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::System::Wmi::{
        IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator,
        WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
    };

    // COM 对象在创建它的 worker 线程里初始化并只在该线程使用（MTA），跨线程仅是把
    // 句柄从 main 移动进 worker 一次，不会并发访问，因此手动声明 Send。
    unsafe impl Send for WmiPanel {}

    pub struct WmiPanel {
        services: IWbemServices,
        /// WmiMonitorBrightnessMethods 实例的 __PATH，调用 WmiSetBrightness 时要用
        method_path: String,
        instance_name: String,
    }

    fn variant_string(v: &VARIANT) -> Result<String, String> {
        unsafe {
            let inner = &v.Anonymous.Anonymous;
            if inner.vt.0 != 8 {
                // VT_BSTR = 8
                return Err(format!("字符串属性类型 unexpected: VT={}", inner.vt.0));
            }
            Ok(inner.Anonymous.bstrVal.to_string())
        }
    }

    fn variant_u32(v: &VARIANT) -> Result<u32, String> {
        // CurrentBrightness 在 MOF 里是 uint8（VT_UI1），个别驱动会给其他整数型，一并兼容
        unsafe {
            let inner = &v.Anonymous.Anonymous;
            match inner.vt.0 {
                17 => Ok(inner.Anonymous.bVal as u32),       // VT_UI1
                18 => Ok(inner.Anonymous.uiVal as u32),      // VT_UI2
                19 => Ok(inner.Anonymous.ulVal),             // VT_UI4
                20 => Ok(inner.Anonymous.ullVal as u32),     // VT_UI8
                3 => Ok(inner.Anonymous.lVal.max(0) as u32), // VT_I4
                2 => Ok(inner.Anonymous.iVal.max(0) as u32), // VT_I2
                other => Err(format!("亮度值类型 unexpected: VT={other}")),
            }
        }
    }

    fn get_prop(obj: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT, String> {
        let mut v = VARIANT::default();
        unsafe {
            obj.Get(name, 0, &mut v, None, None).map_err(|e| e.to_string())?;
        }
        Ok(v)
    }

    fn query_first(services: &IWbemServices, query: &str) -> Result<IWbemClassObject, String> {
        unsafe {
            let enm: IEnumWbemClassObject = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(query),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .map_err(|e| e.to_string())?;
            let mut items: [Option<IWbemClassObject>; 1] = [None];
            let mut returned: u32 = 0;
            enm.Next(WBEM_INFINITE, &mut items, &mut returned)
                .ok()
                .map_err(|e| e.to_string())?;
            if returned == 0 {
                return Err(format!("查询无结果：{query}"));
            }
            items[0].take().ok_or_else(|| "查询结果为空".to_string())
        }
    }

    impl WmiPanel {
        pub fn open() -> Result<Self, String> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let _ = CoInitializeSecurity(
                    None,
                    -1,
                    None,
                    None,
                    RPC_C_AUTHN_LEVEL_DEFAULT,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None,
                    EOAC_NONE,
                    None,
                );

                let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| e.to_string())?;
                let services = locator
                    .ConnectServer(&BSTR::from("ROOT\\WMI"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
                    .map_err(|e| e.to_string())?;
                CoSetProxyBlanket(
                    &services,
                    RPC_C_AUTHN_WINNT,
                    RPC_C_AUTHZ_NONE,
                    None,
                    RPC_C_AUTHN_LEVEL_CALL,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None,
                    EOAC_NONE,
                )
                .map_err(|e| e.to_string())?;

                // 先确认这台机器真有 WMI 亮度设备，并拿到实例名
                let bright = query_first(&services, "SELECT * FROM WmiMonitorBrightness")?;
                let name_var = get_prop(&bright, w!("InstanceName"))?;
                let instance_name = variant_string(&name_var)?;

                let methods = query_first(&services, "SELECT * FROM WmiMonitorBrightnessMethods")?;
                let path_var = get_prop(&methods, w!("__PATH"))?;
                let method_path = variant_string(&path_var)?;

                Ok(Self { services, method_path, instance_name })
            }
        }
    }

    impl Panel for WmiPanel {
        fn name(&self) -> String {
            self.instance_name.clone()
        }
        fn backend(&self) -> &'static str {
            "WMI"
        }
        fn get(&self) -> Result<u32, String> {
            let obj = query_first(&self.services, "SELECT CurrentBrightness FROM WmiMonitorBrightness")?;
            let v = get_prop(&obj, w!("CurrentBrightness"))?;
            variant_u32(&v)
        }
        fn set(&self, value: u32) -> Result<(), String> {
            unsafe {
                // 取类对象 → 取方法签名 → 生成入参实例 → 填 Timeout/Brightness → ExecMethod
                let mut class: Option<IWbemClassObject> = None;
                self.services
                    .GetObject(
                        &BSTR::from("WmiMonitorBrightnessMethods"),
                        Default::default(),
                        None,
                        Some(&mut class),
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                let class = class.ok_or("拿不到 WmiMonitorBrightnessMethods 类对象")?;

                let mut in_sig: Option<IWbemClassObject> = None;
                let mut out_sig: Option<IWbemClassObject> = None;
                class
                    .GetMethod(w!("WmiSetBrightness"), 0, &mut in_sig, &mut out_sig)
                    .map_err(|e| e.to_string())?;
                let in_sig = in_sig.ok_or("拿不到 WmiSetBrightness 的入参定义")?;
                let inst = in_sig.SpawnInstance(0).map_err(|e| e.to_string())?;

                let timeout = VARIANT::from(1u32);
                inst.Put(w!("Timeout"), 0, std::ptr::addr_of!(timeout), 0)
                    .map_err(|e| e.to_string())?;
                let brightness = VARIANT::from(value.min(100) as u8);
                inst.Put(w!("Brightness"), 0, std::ptr::addr_of!(brightness), 0)
                    .map_err(|e| e.to_string())?;

                self.services
                    .ExecMethod(
                        &BSTR::from(self.method_path.as_str()),
                        &BSTR::from("WmiSetBrightness"),
                        Default::default(),
                        None,
                        &inst,
                        None,
                        None,
                    )
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
        }
    }
}
